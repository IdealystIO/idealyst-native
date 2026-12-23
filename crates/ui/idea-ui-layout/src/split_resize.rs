//! [`SplitResize`] — a [`SplitView`](crate::SplitView) whose rule is a
//! handle: dragging it, its arrow keys, or a double press set the side
//! region's width.
//!
//! The side region (Nav: the list; Detail: the panel; Inspector: the
//! pane) takes its width from a signal the app owns, so the app decides
//! what to keep and where (`on_end` reports once a drag or a key step is
//! over: persist there, not on every move). The width stays inside
//! `min..=max` and leaves the other region at least `keep_other`, which
//! needs the split's own width: measured from its frame's layout.
//!
//! The handle is an 8 px strip centred on the 1 px rule, over both
//! regions, with the column-resize cursor. It shows a line in the theme's
//! focus-ring colour while it is hovered, dragged or focused. It is a
//! focusable pressable (Tab reaches it; `Role::Separator`, named by the
//! layout labels' `resize_split`): Left and Right move it 16 px (64 with
//! Shift), Home and End to the narrowest and widest, Enter or Space
//! resets. Below the width the regions sit beside each other at, there is
//! no handle: the regions take their narrow forms as before, and the
//! handle is disabled so focus skips it.
//!
//! [`AppFrame`](crate::AppFrame) takes the same [`SplitResize`] for its
//! pinned sidebar, with the same handle on the sidebar's edge.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use idea_ui::tokens;
use runtime_core::{
    component, on_key, on_scope_drop, signal, ui, AppKeyEvent, Cursor, Element, IntoElement, KeyOutcome, LayoutSubscription, Length,
    PointerEvents, Position, Role, Signal, StyleRules, Tokenized, TouchEvent, TouchPhase, TouchResponse, ViewHandle,
};

/// The narrowest a resizable side region gets, unless
/// [`SplitResize::min`] says otherwise.
pub const SPLIT_RESIZE_MIN: f32 = 200.0;

/// How wide the other region stays at least while the side one is dragged
/// wider, unless [`SplitResize::keep_other`] says otherwise.
pub const SPLIT_RESIZE_KEEP_OTHER: f32 = 320.0;

/// One arrow-key step of a focused handle, and one with Shift held.
pub const SPLIT_RESIZE_STEP: f32 = 16.0;
pub const SPLIT_RESIZE_STEP_LARGE: f32 = 64.0;

/// Two presses on the handle closer together than this reset the width,
/// as a double-click resets a table column.
pub const SPLIT_RESIZE_DOUBLE_PRESS_NS: u64 = 400_000_000;

/// The handle's hit strip: wider than the rule it sits on, so it is easy
/// to grab, and centred on it.
const HIT_WIDTH: f32 = 8.0;
/// The line the handle shows while it is hovered, dragged or focused.
const LINE_WIDTH: f32 = 2.0;
/// Over both regions' content, so the strip takes the pointer on either
/// side of the rule.
const HANDLE_Z: i32 = 5;

/// Make a [`SplitView`](crate::SplitView)'s rule a handle that drags the
/// side region's width (`SplitView(resize = Some(SplitResize::new(width)))`).
///
/// ```ignore
/// let width = signal(prefs.preview_width.unwrap_or(600.0));
/// SplitView(
///     mode = SplitMode::Detail,
///     first = chat,
///     second = preview,
///     resize = Some(SplitResize::new(width).min(360.0).keep_other(420.0).on_end(save_width)),
/// )
/// ```
#[derive(Clone)]
pub struct SplitResize {
    pub(crate) width: Signal<f32>,
    min: f32,
    max: Option<f32>,
    keep_other: f32,
    reset_to: f32,
    label: Option<String>,
    on_end: Option<Rc<dyn Fn(f32)>>,
}

impl SplitResize {
    /// The side region's width, controlled: the app owns `width` (Nav: the
    /// list; Detail and Inspector: the panel or pane), and a drag writes
    /// it live. It replaces the split's `width`. Its value now is what a
    /// double press resets to, unless [`reset_to`](Self::reset_to) says
    /// otherwise.
    pub fn new(width: Signal<f32>) -> Self {
        Self {
            width,
            min: SPLIT_RESIZE_MIN,
            max: None,
            keep_other: SPLIT_RESIZE_KEEP_OTHER,
            reset_to: width.peek(),
            label: None,
            on_end: None,
        }
    }

    /// The narrowest the side region gets, px. Default
    /// [`SPLIT_RESIZE_MIN`].
    pub fn min(mut self, px: f32) -> Self {
        self.min = px.max(0.0);
        self
    }

    /// The widest the side region gets, px. Default: as wide as
    /// `keep_other` allows.
    pub fn max(mut self, px: f32) -> Self {
        self.max = Some(px);
        self
    }

    /// The other region stays at least this wide, px. Default
    /// [`SPLIT_RESIZE_KEEP_OTHER`]. Where the split is too narrow for both,
    /// the side region keeps its `min`.
    pub fn keep_other(mut self, px: f32) -> Self {
        self.keep_other = px.max(0.0);
        self
    }

    /// The width a double press (or Enter on the focused handle) puts
    /// back. Default: the width signal's value when this was made.
    pub fn reset_to(mut self, px: f32) -> Self {
        self.reset_to = px;
        self
    }

    /// The handle's accessible name. Default: the layout labels'
    /// `resize_split`, or `resize_sidebar` on an [`AppFrame`](crate::AppFrame).
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Called once with the width when a drag, a key step or a reset is
    /// over: where an app keeps the width. Not called for each move of a
    /// drag (the signal has those).
    pub fn on_end(mut self, f: impl Fn(f32) + 'static) -> Self {
        self.on_end = Some(Rc::new(f));
        self
    }

    /// [`max`](Self::max) of `px` unless the app set one.
    pub(crate) fn default_max(mut self, px: f32) -> Self {
        self.max.get_or_insert(px);
        self
    }

    /// The range the side region's width is kept in, in a split `split`
    /// wide (`0` before it is measured, when only `min` and `max` apply).
    pub(crate) fn bounds(&self, split: f32) -> (f32, f32) {
        let mut max = self.max.unwrap_or(f32::INFINITY);
        if split > 0.0 {
            max = max.min(split - self.keep_other);
        }
        (self.min, max.max(self.min))
    }

    /// `w` held in [`bounds`](Self::bounds), on whole pixels.
    pub(crate) fn clamp(&self, w: f32, split: f32) -> f32 {
        let (lo, hi) = self.bounds(split);
        w.clamp(lo, hi).round()
    }

    /// The width a focused handle's key moves to, or `None` for a key it
    /// does not take. `grow` is the direction that widens the side region
    /// (`1.0` when it is on the left, so the handle is on its right).
    pub(crate) fn key_width(&self, key: &str, shift: bool, current: f32, split: f32, grow: f32) -> Option<f32> {
        let step = if shift { SPLIT_RESIZE_STEP_LARGE } else { SPLIT_RESIZE_STEP };
        let (lo, hi) = self.bounds(split);
        let w = match key {
            "ArrowRight" => current + grow * step,
            "ArrowLeft" => current - grow * step,
            "Home" => lo,
            "End" if hi.is_finite() => hi,
            _ => return None,
        };
        Some(self.clamp(w, split))
    }
}

/// Where a drag lands: the width it started at plus the pointer's travel
/// toward the widening side, held in the bounds.
pub(crate) fn dragged_width(resize: &SplitResize, start: f32, travel: f32, grow: f32, split: f32) -> f32 {
    resize.clamp(start + grow * travel, split)
}

/// What the handle needs from the split it sits in.
#[derive(Clone)]
pub(crate) struct HandleSeat {
    /// The split's measured width, `0` until it lays out.
    pub split: Signal<f32>,
    /// Whether the regions sit beside each other now. TRACKED.
    pub shown: Rc<dyn Fn() -> bool>,
    /// The side region is on the left (Nav): its rule is its right edge,
    /// and moving right widens it.
    pub side_on_left: bool,
    /// Set while a drag is under way.
    pub dragging: Signal<bool>,
    /// The handle's name where the [`SplitResize`] gives none.
    pub label: String,
    pub test_id: &'static str,
}

/// The side region's width as the split draws it.
pub(crate) fn drawn_width(resize: &SplitResize, split: Signal<f32>) -> f32 {
    resize.clamp(resize.width.get(), split.get())
}

/// Seed `split` from the frame's width and follow its layout, for as long
/// as the building scope lives. The fill for the split frame's `on_mount`.
pub(crate) fn measure_split(split: Signal<f32>) -> impl FnOnce(&ViewHandle) + 'static {
    let sub: Rc<RefCell<Option<LayoutSubscription>>> = Rc::default();
    {
        let sub = sub.clone();
        on_scope_drop(move || drop(sub.borrow_mut().take()));
    }
    move |frame| {
        if let Some(f) = frame.frame().filter(|f| f.width > 0.0) {
            split.set(f.width);
        }
        *sub.borrow_mut() = Some(frame.on_layout(move |w, _| {
            if w > 0.0 && (w - split.peek()).abs() >= 0.5 {
                split.set(w);
            }
        }));
    }
}

/// The handle: its strip, its drag, its keys.
#[component]
pub(crate) fn ResizeHandle(#[prop(required)] resize: SplitResize, #[prop(required)] seat: HandleSeat) -> Element {
    let HandleSeat { split, shown, side_on_left, dragging, label: seat_label, test_id } = seat;
    let grow = if side_on_left { 1.0 } else { -1.0 };
    let hovered = signal(false);
    let focused = signal(false);

    let end = {
        let on_end = resize.on_end.clone();
        Rc::new(move |w: f32| {
            if let Some(f) = &on_end {
                f(w);
            }
        })
    };
    let reset = {
        let resize = resize.clone();
        let end = end.clone();
        Rc::new(move || {
            let w = resize.clamp(resize.reset_to, split.peek());
            resize.width.set(w);
            end(w);
        })
    };

    // Keys reach a focused handle through the app's key listener: a view
    // takes no key events of its own.
    {
        let resize = resize.clone();
        let end = end.clone();
        let shown = shown.clone();
        on_key(move |ev: &AppKeyEvent| {
            if !ev.is_press() || !focused.peek() || !runtime_core::untrack(|| shown()) {
                return KeyOutcome::Default;
            }
            let current = resize.clamp(resize.width.peek(), split.peek());
            match resize.key_width(&ev.key, ev.shift, current, split.peek(), grow) {
                Some(w) => {
                    resize.width.set(w);
                    end(w);
                    KeyOutcome::PreventDefault
                }
                None => KeyOutcome::Default,
            }
        });
    }

    // Gesture-local state: nothing renders from it. Deltas come from
    // `window_position`: the strip moves with the width it sets, so a
    // strip-relative coordinate would chase the drag.
    let start = Rc::new(Cell::new(None::<(f32, f32)>));
    let moved = Rc::new(Cell::new(false));
    let last_press_ns = Rc::new(Cell::new(0_u64));
    let touch = {
        let resize = resize.clone();
        let reset = reset.clone();
        let end = end.clone();
        move |ev: &TouchEvent| -> TouchResponse {
            match ev.phase {
                TouchPhase::Began => {
                    let previous = last_press_ns.replace(ev.timestamp_ns);
                    if previous != 0 && ev.timestamp_ns.saturating_sub(previous) < SPLIT_RESIZE_DOUBLE_PRESS_NS {
                        last_press_ns.set(0);
                        start.set(None);
                        dragging.set(false);
                        reset();
                        return TouchResponse::CLAIMED;
                    }
                    let now = resize.clamp(resize.width.peek(), split.peek());
                    start.set(Some((ev.window_position.x, now)));
                    moved.set(false);
                    dragging.set(true);
                    TouchResponse::CLAIMED
                }
                TouchPhase::Moved => {
                    if let Some((x0, w0)) = start.get() {
                        let w = dragged_width(&resize, w0, ev.window_position.x - x0, grow, split.peek());
                        moved.set(true);
                        if (w - resize.width.peek()).abs() >= 0.5 {
                            resize.width.set(w);
                        }
                    }
                    TouchResponse::CLAIMED
                }
                TouchPhase::Ended => {
                    dragging.set(false);
                    // A press without movement is not a resize.
                    if start.take().is_some() && moved.replace(false) {
                        end(resize.width.peek());
                    }
                    TouchResponse::CLAIMED
                }
                TouchPhase::Cancelled => {
                    dragging.set(false);
                    moved.set(false);
                    if let Some((_, w0)) = start.take() {
                        resize.width.set(w0);
                    }
                    TouchResponse::CLAIMED
                }
                TouchPhase::Hovered => TouchResponse::IGNORED,
            }
        }
    };

    let strip_style = {
        let resize = resize.clone();
        let shown = shown.clone();
        move || strip_rules(shown(), drawn_width(&resize, split), side_on_left)
    };
    let line_style = move || line_rules(hovered.get() || dragging.get() || focused.get());
    let grip = ui! {
        view(style = grip_rules()) {
            view(style = line_style) {}
        }.on_touch(touch)
    };
    let label = resize.label.clone().unwrap_or(seat_label);
    // `pressable` is a builder, not a `ui!` tag: it is what makes the
    // handle a Tab stop. Enter or Space on it resets, the keyboard's
    // double press.
    runtime_core::pressable(vec![grip], move || reset())
        .with_style(strip_style)
        .disabled({
            let shown = shown.clone();
            move || !shown()
        })
        .on_hover(move |on| hovered.set(on))
        .on_focus(move |on| focused.set(on))
        .a11y_role(Role::Separator)
        .a11y_label(label)
        .test_id(test_id)
        .into_element()
}

/// The strip: absolutely placed over the rule in the split's frame, the
/// rule `side` px in from the side region's outer edge. Collapsed and deaf
/// while the regions are not beside each other.
fn strip_rules(shown: bool, side: f32, side_on_left: bool) -> StyleRules {
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    if !shown {
        return StyleRules {
            position: Some(Position::Absolute),
            width: px(0.0),
            height: px(0.0),
            opacity: Some(Tokenized::Literal(0.0)),
            pointer_events: Some(PointerEvents::None),
            ..Default::default()
        };
    }
    let edge = px(side - HIT_WIDTH / 2.0);
    StyleRules {
        position: Some(Position::Absolute),
        top: px(0.0),
        bottom: px(0.0),
        left: if side_on_left { edge.clone() } else { None },
        right: if side_on_left { None } else { edge },
        width: px(HIT_WIDTH),
        z_index: Some(HANDLE_Z),
        cursor: Some(Cursor::ColResize),
        ..Default::default()
    }
}

/// The strip's content: fills it, and carries the drag.
fn grip_rules() -> StyleRules {
    StyleRules {
        position: Some(Position::Absolute),
        top: Some(Tokenized::Literal(Length::Px(0.0))),
        bottom: Some(Tokenized::Literal(Length::Px(0.0))),
        left: Some(Tokenized::Literal(Length::Px(0.0))),
        right: Some(Tokenized::Literal(Length::Px(0.0))),
        ..Default::default()
    }
}

/// The line down the strip's middle: the focus-ring colour while the
/// handle is active, nothing at rest (the rule under it is the split's).
fn line_rules(active: bool) -> StyleRules {
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    StyleRules {
        position: Some(Position::Absolute),
        top: px(0.0),
        bottom: px(0.0),
        left: px((HIT_WIDTH - LINE_WIDTH) / 2.0),
        width: px(LINE_WIDTH),
        background: active.then(|| tokens().color.focus_ring()),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resize() -> SplitResize {
        idea_theme::testing::with_test_world(|| SplitResize::new(signal(300.0)))
    }

    #[test]
    fn the_width_stays_between_min_and_what_leaves_the_other_region() {
        let r = resize();
        assert_eq!(r.clamp(100.0, 1200.0), SPLIT_RESIZE_MIN);
        assert_eq!(r.clamp(2000.0, 1200.0), 1200.0 - SPLIT_RESIZE_KEEP_OTHER);
        assert_eq!(r.clamp(450.4, 1200.0), 450.0, "whole pixels");
        // Unmeasured: only min and max apply.
        assert_eq!(r.clamp(2000.0, 0.0), 2000.0);
        let r = r.max(500.0);
        assert_eq!(r.clamp(2000.0, 0.0), 500.0);
        assert_eq!(r.clamp(2000.0, 600.0), SPLIT_RESIZE_MIN.max(600.0 - SPLIT_RESIZE_KEEP_OTHER));
    }

    /// A split too narrow for both keeps the side region's minimum: the
    /// other region gives way, never the floor.
    #[test]
    fn a_split_too_narrow_for_both_keeps_the_side_minimum() {
        let r = resize().min(260.0);
        assert_eq!(r.bounds(400.0), (260.0, 260.0));
        assert_eq!(r.clamp(900.0, 400.0), 260.0);
    }

    #[test]
    fn a_drag_widens_toward_the_side_regions_rule() {
        let r = resize();
        // Nav: the list is on the left, its rule on its right.
        assert_eq!(dragged_width(&r, 300.0, 40.0, 1.0, 1200.0), 340.0);
        // Detail and Inspector: the pane is on the right; moving left widens.
        assert_eq!(dragged_width(&r, 300.0, -40.0, -1.0, 1200.0), 340.0);
        assert_eq!(dragged_width(&r, 300.0, 40.0, -1.0, 1200.0), 260.0);
        assert_eq!(dragged_width(&r, 300.0, -500.0, 1.0, 1200.0), SPLIT_RESIZE_MIN);
    }

    #[test]
    fn keys_step_and_jump_to_the_ends() {
        let r = resize();
        assert_eq!(r.key_width("ArrowRight", false, 300.0, 1200.0, 1.0), Some(316.0));
        assert_eq!(r.key_width("ArrowRight", true, 300.0, 1200.0, 1.0), Some(364.0));
        // A pane on the right: the arrow moves the handle, so Right narrows.
        assert_eq!(r.key_width("ArrowRight", false, 300.0, 1200.0, -1.0), Some(284.0));
        assert_eq!(r.key_width("ArrowLeft", false, 300.0, 1200.0, -1.0), Some(316.0));
        assert_eq!(r.key_width("Home", false, 300.0, 1200.0, 1.0), Some(SPLIT_RESIZE_MIN));
        assert_eq!(r.key_width("End", false, 300.0, 1200.0, 1.0), Some(1200.0 - SPLIT_RESIZE_KEEP_OTHER));
        // Unmeasured and unbounded: End has nowhere to go.
        assert_eq!(r.key_width("End", false, 300.0, 0.0, 1.0), None);
        assert_eq!(r.key_width("a", false, 300.0, 1200.0, 1.0), None);
    }

    #[test]
    fn the_strip_sits_centred_on_the_rule_and_hides_below_beside() {
        idea_theme::testing::with_test_world(|| {
            let nav = strip_rules(true, 240.0, true);
            assert_eq!(nav.left, Some(Tokenized::Literal(Length::Px(240.0 - HIT_WIDTH / 2.0))));
            assert_eq!(nav.right, None);
            assert_eq!(nav.cursor, Some(Cursor::ColResize));
            let pane = strip_rules(true, 320.0, false);
            assert_eq!(pane.right, Some(Tokenized::Literal(Length::Px(320.0 - HIT_WIDTH / 2.0))));
            let hidden = strip_rules(false, 320.0, false);
            assert_eq!(hidden.pointer_events, Some(PointerEvents::None));
            assert_eq!(hidden.width, Some(Tokenized::Literal(Length::Px(0.0))));
            assert!(line_rules(false).background.is_none());
            assert_eq!(line_rules(true).background, Some(tokens().color.focus_ring()));
        });
    }
}
