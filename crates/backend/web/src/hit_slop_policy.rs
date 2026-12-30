//! Pure rules for hit slop on the web (`primitives::hit_slop`): which
//! numbers count, and what becomes of the browser's compatibility events
//! after a press went to a control through its slop. No DOM access here, so
//! every rule is checked directly by the tests at the bottom (which run in
//! the browser test binary only because this crate compiles for `wasm32`
//! alone).
//!
//! The decision of which control takes a press lives in
//! `runtime_shared::touch::hit_slop::resolve`; this module holds only what
//! the DOM adds around it.

use runtime_shared::touch::hit_slop::{HitRect, MAX_HIT_REACH_PX};
use runtime_shared::TouchPoint;

/// How long after a slop press a `click` still belongs to it, in ms. A
/// press the browser turns into a click delivers it within a frame or two
/// of the release; a longer gap means the click has another cause.
pub(crate) const CLICK_WINDOW_MS: f64 = 1500.0;

/// A computed custom-property value (`"8px"`, or `""` when the property is
/// unset or unregistered) as px. Only a plain positive px length counts, as
/// `HitSlop::of` counts only absolute lengths.
pub(crate) fn parse_px(computed: &str) -> f32 {
    let Some(number) = computed.trim().strip_suffix("px") else {
        return 0.0;
    };
    match number.trim().parse::<f32>() {
        Ok(v) if v.is_finite() && v > 0.0 => v,
        _ => 0.0,
    }
}

/// Whether a computed `overflow` pair clips its box: anything but
/// `visible` on either axis (`hidden`, `clip`, `auto`, `scroll`).
pub(crate) fn clips(overflow_x: &str, overflow_y: &str) -> bool {
    overflow_x.trim() != "visible" || overflow_y.trim() != "visible"
}

/// A box with no area (`display: none`, `display: contents`, a collapsed
/// element) takes no press, so it has no tap area either.
pub(crate) fn has_area(r: &HitRect) -> bool {
    r.width > 0.0 && r.height > 0.0
}

/// Whether a computed `overflow` pair makes the element a scroller: `auto`
/// or `scroll` on either axis. A scroller takes no slop, except a text
/// field or text area (`tag` is its lower-case tag name), which scrolls its
/// own text (`overflow: auto` is a `<textarea>`'s default) and is still a
/// press owner.
pub(crate) fn is_scroller(tag: &str, overflow_x: &str, overflow_y: &str) -> bool {
    if matches!(tag, "textarea" | "input") {
        return false;
    }
    [overflow_x, overflow_y].iter().any(|o| matches!(o.trim(), "auto" | "scroll" | "overlay"))
}

/// The marked elements that may take slop: press owners (`data-iy-owner`,
/// or `data-iy-focusable` for a focusable view) that are not a slider or
/// embedded content.
pub(crate) const CANDIDATE_SELECTOR: &str = "[data-iy-owner]:not(canvas,video,iframe,object,embed,input[type=range]),\
     [data-iy-focusable]:not(canvas,video,iframe,object,embed,input[type=range])";

/// Every marked element, sliders and embedded content included: all of them
/// are press owners for the ordinary hit test, so another control's slop
/// never takes a press on their own box.
pub(crate) const OWNER_SELECTOR: &str = "[data-iy-owner],[data-iy-focusable]";

/// A disabled control: a form control, or the `disabled` attribute the
/// backend writes on any other (`set_disabled`).
pub(crate) const DISABLED_SELECTOR: &str = ":disabled,[disabled]";

/// A portal's root element: the root of its layer.
pub(crate) const LAYER_SELECTOR: &str = "[data-portal-id],[data-ssr-portal]";

/// The reach the scan looks for around the point: the most any side can
/// have.
pub(crate) const SCAN_REACH_PX: f32 = MAX_HIT_REACH_PX;

/// Whether a `pointerdown` may use slop: the primary button (a touch or pen
/// contact reports button 0), and not the macOS Ctrl-click that stands for a
/// secondary press.
pub(crate) fn uses_slop(button: i16, mac_ctrl_click: bool) -> bool {
    button == 0 && !mac_ctrl_click
}

/// What happens to the compatibility `mousedown` of a slop press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MouseDown {
    /// Not this press's: leave it alone.
    Pass,
    /// Stop the original and cancel its default (no focus move, no text
    /// selection at the wrong place), then send a copy to the control and,
    /// unless something cancels the copy, focus the control.
    Replay,
    /// Stop and cancel the original and send nothing: the press's
    /// `pointerdown` was cancelled, which suppresses the compatibility
    /// mouse events.
    Swallow,
}

/// What happens to the `click` that ends a slop press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Click {
    /// Not this press's, or already aimed at the control (a captured
    /// press): let it through.
    Pass,
    /// Stop and cancel the original and send a copy to the control.
    Redirect,
    /// Stop and cancel the original: the release was outside the tap area.
    Drop,
}

/// A press that went to a control through its slop, waiting for the events
/// that follow its `pointerdown`.
#[derive(Clone, Debug)]
pub(crate) struct SlopPress<N> {
    pub pointer_id: i32,
    /// The control the press went to.
    pub node: N,
    /// The `pointerdown` copy was cancelled, so the browser sends no
    /// compatibility mouse events for it.
    pub cancelled: bool,
    /// The control is disabled: the press is taken and nothing is sent to
    /// it, so it stays inert and nothing behind it fires.
    pub inert: bool,
    /// The press's compatibility `mousedown` has not come yet.
    pub awaiting_mousedown: bool,
    /// The control's tap area, in viewport px: where a release still
    /// completes the press.
    pub area: HitRect,
    /// The element the press's events are sent to: the control, or what
    /// the ordinary hit test finds inside it at the probe point.
    pub target: N,
    /// `Event.timeStamp` of the pointer's release, in ms; `None` while the
    /// pointer is down. A held press never expires: only the click that
    /// follows a release has a window.
    pub released_ms: Option<f64>,
}

/// The slop press in flight, if any. One at a time: a later press replaces
/// an earlier one, as a later `pointerdown` ends the browser's own chain.
#[derive(Debug)]
pub(crate) struct Tracker<N> {
    current: Option<SlopPress<N>>,
}

impl<N> Default for Tracker<N> {
    fn default() -> Self {
        Tracker { current: None }
    }
}

impl<N: Clone> Tracker<N> {
    /// A press of any kind begins: whatever slop press was in flight is
    /// over.
    pub(crate) fn clear(&mut self) -> Option<SlopPress<N>> {
        self.current.take()
    }

    /// A slop press begins.
    pub(crate) fn begin(&mut self, press: SlopPress<N>) {
        self.current = Some(press);
    }

    /// The press's compatibility `mousedown` arrives. `primary` is whether
    /// it is the primary button's.
    pub(crate) fn mousedown(&mut self, primary: bool) -> (MouseDown, Option<SlopPress<N>>) {
        let Some(press) = self.current.as_mut() else {
            return (MouseDown::Pass, None);
        };
        if !primary || !press.awaiting_mousedown {
            return (MouseDown::Pass, None);
        }
        press.awaiting_mousedown = false;
        let action = if press.cancelled || press.inert { MouseDown::Swallow } else { MouseDown::Replay };
        (action, Some(press.clone()))
    }

    /// The `pointerdown` copy came back cancelled (or not): record it.
    pub(crate) fn set_cancelled(&mut self, pointer_id: i32, cancelled: bool) {
        if let Some(press) = self.current.as_mut().filter(|p| p.pointer_id == pointer_id) {
            press.cancelled = cancelled;
        }
    }

    /// The pointer `pointer_id` lifted at `now_ms`: starts the window in
    /// which the press's click may still come.
    pub(crate) fn released(&mut self, pointer_id: i32, now_ms: f64) {
        if let Some(press) = self.current.as_mut().filter(|p| p.pointer_id == pointer_id) {
            press.released_ms = Some(now_ms);
        }
    }

    /// Whether `pointer_id` is the slop press's pointer.
    pub(crate) fn is_pointer(&self, pointer_id: i32) -> bool {
        self.current.as_ref().is_some_and(|p| p.pointer_id == pointer_id)
    }

    /// A `click` arrives. `detail` is its click count (0 for `click()` and
    /// assistive tech), `inside_control` whether its target is the control
    /// or inside it, `at` where it happened and `now_ms` its time stamp.
    /// A click ends the press either way.
    pub(crate) fn click(
        &mut self,
        detail: i32,
        inside_control: impl Fn(&N) -> bool,
        at: TouchPoint,
        now_ms: f64,
    ) -> (Click, Option<SlopPress<N>>) {
        // A click with no pointer behind it is no part of a press.
        if detail <= 0 {
            return (Click::Pass, None);
        }
        let Some(press) = self.current.take() else {
            return (Click::Pass, None);
        };
        if press.released_ms.is_some_and(|released| now_ms - released > CLICK_WINDOW_MS) {
            return (Click::Pass, None);
        }
        if inside_control(&press.node) {
            (Click::Pass, Some(press))
        } else if press.inert || !press.area.contains(at) {
            (Click::Drop, Some(press))
        } else {
            (Click::Redirect, Some(press))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    fn press(cancelled: bool) -> SlopPress<u32> {
        SlopPress {
            pointer_id: 7,
            node: 1,
            target: 2,
            cancelled,
            inert: false,
            awaiting_mousedown: true,
            area: HitRect::new(10.0, 10.0, 40.0, 40.0),
            released_ms: None,
        }
    }

    #[wasm_bindgen_test]
    fn only_a_plain_positive_px_value_counts() {
        assert_eq!(parse_px("8px"), 8.0);
        assert_eq!(parse_px(" 2.5px "), 2.5);
        assert_eq!(parse_px("0px"), 0.0);
        assert_eq!(parse_px("-4px"), 0.0);
        assert_eq!(parse_px(""), 0.0);
        assert_eq!(parse_px("50%"), 0.0);
        assert_eq!(parse_px("auto"), 0.0);
        assert_eq!(parse_px("1rem"), 0.0);
        assert_eq!(parse_px("NaNpx"), 0.0);
    }

    #[wasm_bindgen_test]
    fn any_overflow_but_visible_clips() {
        assert!(!clips("visible", "visible"));
        assert!(clips("hidden", "visible"));
        assert!(clips("visible", "auto"));
        assert!(clips("clip", "clip"));
        assert!(clips("scroll", "scroll"));
    }

    #[wasm_bindgen_test]
    fn a_box_needs_area_and_a_scroller_takes_no_slop() {
        assert!(has_area(&HitRect::new(100.0, 100.0, 20.0, 20.0)));
        assert!(!has_area(&HitRect::new(0.0, 0.0, 0.0, 10.0)));
        assert!(!has_area(&HitRect::new(0.0, 0.0, 10.0, 0.0)));
        assert!(is_scroller("div", "auto", "visible"));
        assert!(is_scroller("div", "visible", "scroll"));
        assert!(!is_scroller("div", "visible", "visible"));
        assert!(!is_scroller("div", "hidden", "hidden"), "a clip is not a scroller");
        assert!(!is_scroller("textarea", "auto", "auto"), "a text area scrolls its own text");
        assert!(!is_scroller("input", "auto", "auto"));
    }

    #[wasm_bindgen_test]
    fn only_the_primary_button_uses_slop() {
        assert!(uses_slop(0, false));
        assert!(!uses_slop(0, true), "a macOS ctrl-click is a secondary press");
        assert!(!uses_slop(1, false));
        assert!(!uses_slop(2, false));
    }

    #[wasm_bindgen_test]
    fn the_compatibility_mousedown_is_replayed_once() {
        let mut t = Tracker::default();
        assert_eq!(t.mousedown(true).0, MouseDown::Pass, "no slop press in flight");
        t.begin(press(false));
        assert_eq!(t.mousedown(false).0, MouseDown::Pass, "a secondary button's is not this press's");
        let (action, p) = t.mousedown(true);
        assert_eq!((action, p.map(|p| p.target)), (MouseDown::Replay, Some(2)));
        assert_eq!(t.mousedown(true).0, MouseDown::Pass, "the second one is not the press's");
    }

    #[wasm_bindgen_test]
    fn a_cancelled_pointerdown_swallows_the_mousedown() {
        let mut t = Tracker::default();
        t.begin(press(false));
        t.set_cancelled(8, true);
        assert_eq!(t.mousedown(true).0, MouseDown::Replay, "another pointer's cancel is not this press's");
        t.begin(press(false));
        t.set_cancelled(7, true);
        assert_eq!(t.mousedown(true).0, MouseDown::Swallow);
    }

    #[wasm_bindgen_test]
    fn a_click_inside_the_control_goes_through() {
        let mut t = Tracker::default();
        t.begin(press(false));
        let (action, node) = t.click(1, |_| true, TouchPoint::new(0.0, 0.0), 200.0);
        assert_eq!((action, node.map(|p| p.node)), (Click::Pass, Some(1)));
        let (again, _) = t.click(1, |_| true, TouchPoint::new(0.0, 0.0), 200.0);
        assert_eq!(again, Click::Pass, "and ends the press");
    }

    #[wasm_bindgen_test]
    fn a_click_elsewhere_is_redirected_when_released_in_the_tap_area() {
        let mut t = Tracker::default();
        t.begin(press(false));
        let (action, node) = t.click(2, |_| false, TouchPoint::new(12.0, 49.0), 200.0);
        assert_eq!((action, node.map(|p| p.target)), (Click::Redirect, Some(2)));
    }

    #[wasm_bindgen_test]
    fn a_disabled_control_takes_the_press_and_gets_nothing() {
        let mut t = Tracker::default();
        t.begin(SlopPress { inert: true, ..press(false) });
        assert_eq!(t.mousedown(true).0, MouseDown::Swallow);
        let (action, _) = t.click(1, |_| false, TouchPoint::new(20.0, 20.0), 200.0);
        assert_eq!(action, Click::Drop, "even a release on the control");
    }

    #[wasm_bindgen_test]
    fn a_click_released_outside_the_tap_area_is_dropped() {
        let mut t = Tracker::default();
        t.begin(press(false));
        let (action, _) = t.click(1, |_| false, TouchPoint::new(50.0, 30.0), 200.0);
        assert_eq!(action, Click::Drop, "the right and bottom edges are outside");
    }

    #[wasm_bindgen_test]
    fn a_click_with_no_pointer_or_long_after_is_not_the_presss() {
        let mut t = Tracker::default();
        t.begin(press(false));
        let (action, node) = t.click(0, |_| false, TouchPoint::new(20.0, 20.0), 200.0);
        assert_eq!((action, node.is_none()), (Click::Pass, true), "`click()` and assistive tech have detail 0");
        t.begin(press(false));
        t.released(7, 100.0);
        let (action, node) = t.click(1, |_| false, TouchPoint::new(20.0, 20.0), 100.0 + CLICK_WINDOW_MS + 1.0);
        assert_eq!((action, node.is_none()), (Click::Pass, true), "too late after the release");
        let (action, _) = t.click(1, |_| false, TouchPoint::new(20.0, 20.0), 200.0);
        assert_eq!(action, Click::Pass, "the late click ended the press");
    }

    #[wasm_bindgen_test]
    fn a_later_press_ends_the_earlier_one() {
        let mut t = Tracker::default();
        t.begin(press(false));
        assert!(t.is_pointer(7));
        assert!(!t.is_pointer(8));
        assert!(t.clear().is_some());
        assert!(t.clear().is_none());
        assert!(!t.is_pointer(7));
    }

    /// Bug: a press held longer than the click window went to whatever was
    /// under the finger, because the window ran from the pointerdown.
    #[wasm_bindgen_test]
    fn regression_a_slow_slop_press_is_still_redirected() {
        let mut t = Tracker::default();
        t.begin(press(false));
        t.released(7, 100.0 + 5.0 * CLICK_WINDOW_MS);
        let at = TouchPoint::new(20.0, 20.0);
        let (action, _) = t.click(1, |_| false, at, 100.0 + 5.0 * CLICK_WINDOW_MS + 10.0);
        assert_eq!(action, Click::Redirect, "held for 7.5 s, released 10 ms before the click");
    }
}
