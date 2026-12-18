//! The portable half of the crate, with no platform call in it: which value
//! a stackable setting (the title, the edited dot, the title-bar colour)
//! shows, the window state a custom bar follows, where the system buttons
//! sit over the content, what a double-click on a drag region does, and
//! which title text reads on a tinted bar.

use crate::{Frame, Insets};

/// The value set with a `set_*` call, and the ones held by mounted `use_*`
/// calls. The last mounted hold wins; with none, the set value shows.
pub(crate) struct Stack<T> {
    set: Option<T>,
    /// `(id, value)`, in mount order.
    holds: Vec<(u64, T)>,
    next_id: u64,
    /// What the platform was last told. `None`: never told.
    told: Option<T>,
}

impl<T: Clone + PartialEq> Stack<T> {
    /// A stack with nothing set: nothing is told until something is.
    pub(crate) fn new() -> Self {
        Self { set: None, holds: Vec::new(), next_id: 0, told: None }
    }

    /// A stack whose resting value is `base`, already on show (the window
    /// starts with it), so the first call is a change from it.
    pub(crate) fn with_base(base: T) -> Self {
        Self { set: Some(base.clone()), holds: Vec::new(), next_id: 0, told: Some(base) }
    }

    pub(crate) fn set(&mut self, value: T) {
        self.set = Some(value);
    }

    pub(crate) fn hold(&mut self, value: T) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.holds.push((id, value));
        id
    }

    pub(crate) fn update(&mut self, id: u64, value: T) {
        if let Some(hold) = self.holds.iter_mut().find(|(i, _)| *i == id) {
            hold.1 = value;
        }
    }

    pub(crate) fn release(&mut self, id: u64) {
        self.holds.retain(|(i, _)| *i != id);
    }

    /// The value that shows now, `None` when nothing was ever set or held.
    pub(crate) fn shown(&self) -> Option<T> {
        match self.holds.last() {
            Some((_, v)) => Some(v.clone()),
            None => self.set.clone(),
        }
    }

    /// What to tell the platform now, if it changed. Nothing to show (all
    /// holds gone, nothing set) leaves the platform as it is.
    pub(crate) fn take_call(&mut self) -> Option<T> {
        let shown = self.shown()?;
        (self.told.as_ref() != Some(&shown)).then(|| {
            self.told = Some(shown.clone());
            shown
        })
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn holds(&self) -> usize {
        self.holds.len()
    }
}

/// A content size limit, held so a limit is applied only once per change.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Limits {
    pub min: Option<crate::Size>,
    pub max: Option<crate::Size>,
}

impl Limits {
    /// `size` brought inside the limits (a max smaller than the min gives
    /// way to the min). For the legs that resize a window into new limits.
    #[cfg_attr(not(any(test, target_os = "macos", target_os = "windows")), allow(dead_code))]
    pub(crate) fn clamp(&self, size: crate::Size) -> crate::Size {
        let mut w = size.width;
        let mut h = size.height;
        if let Some(max) = self.max {
            w = w.min(max.width);
            h = h.min(max.height);
        }
        if let Some(min) = self.min {
            w = w.max(min.width);
            h = h.max(min.height);
        }
        crate::Size::new(w, h)
    }
}

/// The window's state as the system reports it: what a custom title bar
/// follows to swap its maximise icon and dim while the window is inactive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WindowState {
    /// Maximised (macOS: zoomed).
    pub maximized: bool,
    /// In full screen.
    pub fullscreen: bool,
    /// The window the reader is working in (macOS: key or main; Windows:
    /// the active window; GTK: `is-active`).
    pub active: bool,
}

impl Default for WindowState {
    /// What a run with no window to follow reads: not maximised, not full
    /// screen, and active, so a custom bar is never drawn dimmed for want of
    /// a window to ask.
    fn default() -> Self {
        Self { maximized: false, fullscreen: false, active: true }
    }
}

/// The space the system buttons take over the content: only a hidden title
/// bar puts them there, and in full screen they move to the bar the system
/// slides down over the app, so nothing is over the content then.
/// `measured` is the buttons' corner, as the platform measured it.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
pub(crate) fn insets_over_content(frame: Frame, fullscreen: bool, measured: Insets) -> Insets {
    if frame == Frame::HiddenTitleBar && !fullscreen {
        measured
    } else {
        Insets::default()
    }
}

/// What a double-click on a drag region does: the system's setting for a
/// double-click on a title bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DoubleClickAction {
    /// Maximise the window, or restore a maximised one (macOS: zoom).
    ToggleMaximize,
    /// Minimise the window.
    Minimize,
    /// Nothing.
    Nothing,
}

/// The macOS setting (System Settings › Desktop & Dock › "Double-click a
/// window's title bar to"). `action` is `AppleActionOnDoubleClick`:
/// `Maximize` is Zoom; `Fill` (macOS 15) has no public call, so it zooms,
/// the nearest the system offers; `Minimize`; `None`. Without it, the
/// older `AppleMiniaturizeOnDoubleClick` decides, and with neither the
/// window zooms, the system default.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
pub(crate) fn macos_double_click(action: Option<&str>, legacy_minimize: Option<bool>) -> DoubleClickAction {
    match action {
        Some("Minimize") => DoubleClickAction::Minimize,
        Some("None") => DoubleClickAction::Nothing,
        Some(_) => DoubleClickAction::ToggleMaximize,
        None if legacy_minimize == Some(true) => DoubleClickAction::Minimize,
        None => DoubleClickAction::ToggleMaximize,
    }
}

/// The GTK setting (`gtk-titlebar-double-click`): `toggle-maximize` (the
/// default), `minimize`, and `none`, `lower` or `menu`, which a drag region
/// has nothing to do for.
#[cfg_attr(not(any(test, target_os = "linux")), allow(dead_code))]
pub(crate) fn gtk_double_click(setting: Option<&str>) -> DoubleClickAction {
    match setting {
        None | Some("toggle-maximize") => DoubleClickAction::ToggleMaximize,
        Some("minimize") => DoubleClickAction::Minimize,
        Some(_) => DoubleClickAction::Nothing,
    }
}

/// One press on a drag region: when (ms, any monotonic clock) and where
/// (px, any fixed origin).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Press {
    pub at_ms: u64,
    pub x: f32,
    pub y: f32,
}

/// Tells a double-click from two presses, for the platforms that hand a
/// drag region no click count (Windows, GTK): the second press within the
/// system's double-click time and distance of the first. A third press
/// starts over, as the system's own title bar does.
#[derive(Default)]
#[cfg_attr(not(any(test, target_os = "windows", target_os = "linux")), allow(dead_code))]
pub(crate) struct DoubleClick {
    last: Option<Press>,
}

#[cfg_attr(not(any(test, target_os = "windows", target_os = "linux")), allow(dead_code))]
impl DoubleClick {
    /// Whether `press` completes a double-click. `max_ms` and `max_distance`
    /// are the system's (Windows `GetDoubleClickTime` and `SM_CXDOUBLECLK`,
    /// GTK's `gtk-double-click-time` and `-distance`).
    pub(crate) fn press(&mut self, press: Press, max_ms: u64, max_distance: f32) -> bool {
        let double = self.last.is_some_and(|last| {
            press.at_ms >= last.at_ms
                && press.at_ms - last.at_ms <= max_ms
                && (press.x - last.x).abs() <= max_distance
                && (press.y - last.y).abs() <= max_distance
        });
        self.last = if double { None } else { Some(press) };
        double
    }
}

/// Whether light title text reads better than dark on `color` (the title
/// bar's tint): whichever of white and black has the higher contrast ratio
/// against it (WCAG relative luminance). Transparency is ignored: the tint
/// is drawn over the window, whose colour this can't know.
#[cfg_attr(not(any(test, target_os = "macos", target_os = "windows")), allow(dead_code))]
pub(crate) fn light_text_on(color: runtime_shared::color::Rgba) -> bool {
    let [r, g, b, _] = color.to_srgb_f32();
    let lin = runtime_shared::color::srgb_channel_to_linear;
    let l = 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
    // Contrast with white (1.05 / (l + 0.05)) beats contrast with black
    // ((l + 0.05) / 0.05) below this luminance.
    const EQUAL_CONTRAST: f32 = 0.179;
    l < EQUAL_CONTRAST
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Size;

    #[test]
    fn the_last_mounted_hold_wins_and_the_set_value_returns_after() {
        let mut s = Stack::new();
        assert_eq!(s.take_call(), None, "nothing set: nothing told");
        s.set("Doc".to_string());
        assert_eq!(s.take_call(), Some("Doc".to_string()));
        let a = s.hold("A".to_string());
        let b = s.hold("B".to_string());
        assert_eq!(s.take_call(), Some("B".to_string()));
        s.update(a, "A2".to_string());
        assert_eq!(s.take_call(), None, "an earlier hold changing shows nothing new");
        s.release(b);
        assert_eq!(s.take_call(), Some("A2".to_string()));
        s.release(a);
        assert_eq!(s.take_call(), Some("Doc".to_string()));
    }

    #[test]
    fn with_nothing_set_the_last_value_stays_when_the_holds_go() {
        let mut s = Stack::new();
        let a = s.hold("A".to_string());
        assert_eq!(s.take_call(), Some("A".to_string()));
        s.release(a);
        assert_eq!(s.take_call(), None);
    }

    #[test]
    fn a_based_stack_tells_only_changes_from_its_base() {
        let mut s = Stack::with_base(false);
        assert_eq!(s.take_call(), None, "the window already shows the base");
        let a = s.hold(true);
        assert_eq!(s.take_call(), Some(true));
        s.release(a);
        assert_eq!(s.take_call(), Some(false), "back to the base");
    }

    #[test]
    fn limits_clamp_a_size_and_the_minimum_wins_a_conflict() {
        let l = Limits { min: Some(Size::new(400.0, 300.0)), max: Some(Size::new(800.0, 600.0)) };
        assert_eq!(l.clamp(Size::new(100.0, 1000.0)), Size::new(400.0, 600.0));
        assert_eq!(l.clamp(Size::new(500.0, 500.0)), Size::new(500.0, 500.0));
        let conflict = Limits { min: Some(Size::new(900.0, 100.0)), max: Some(Size::new(800.0, 600.0)) };
        assert_eq!(conflict.clamp(Size::new(850.0, 200.0)).width, 900.0);
        assert_eq!(Limits::default().clamp(Size::new(3.0, 4.0)), Size::new(3.0, 4.0));
    }

    #[test]
    fn the_system_buttons_are_over_the_content_only_with_a_hidden_title_bar_out_of_full_screen() {
        let corner = Insets { top: 52.0, right: 0.0, bottom: 0.0, left: 90.0 };
        assert_eq!(insets_over_content(Frame::HiddenTitleBar, false, corner), corner);
        assert_eq!(insets_over_content(Frame::HiddenTitleBar, true, corner), Insets::default(), "full screen");
        assert_eq!(insets_over_content(Frame::Standard, false, corner), Insets::default());
        assert_eq!(insets_over_content(Frame::Frameless, false, corner), Insets::default());
    }

    #[test]
    fn a_window_nobody_reports_on_reads_active_and_not_maximised() {
        let s = WindowState::default();
        assert!(s.active && !s.maximized && !s.fullscreen);
    }

    #[test]
    fn the_macos_double_click_setting_picks_zoom_minimise_or_nothing() {
        use DoubleClickAction::*;
        assert_eq!(macos_double_click(Some("Maximize"), None), ToggleMaximize);
        assert_eq!(macos_double_click(Some("Fill"), None), ToggleMaximize, "no public fill: zoom");
        assert_eq!(macos_double_click(Some("Minimize"), None), Minimize);
        assert_eq!(macos_double_click(Some("None"), Some(true)), Nothing, "the new key wins");
        assert_eq!(macos_double_click(None, Some(true)), Minimize, "the older key");
        assert_eq!(macos_double_click(None, Some(false)), ToggleMaximize);
        assert_eq!(macos_double_click(None, None), ToggleMaximize, "the system default");
    }

    #[test]
    fn the_gtk_double_click_setting_picks_maximise_minimise_or_nothing() {
        use DoubleClickAction::*;
        assert_eq!(gtk_double_click(None), ToggleMaximize);
        assert_eq!(gtk_double_click(Some("toggle-maximize")), ToggleMaximize);
        assert_eq!(gtk_double_click(Some("minimize")), Minimize);
        assert_eq!(gtk_double_click(Some("menu")), Nothing);
        assert_eq!(gtk_double_click(Some("none")), Nothing);
    }

    #[test]
    fn two_close_presses_are_a_double_click_and_a_third_starts_over() {
        let mut d = DoubleClick::default();
        let at = |at_ms, x| Press { at_ms, x, y: 10.0 };
        assert!(!d.press(at(1_000, 40.0), 500, 4.0));
        assert!(d.press(at(1_300, 42.0), 500, 4.0), "within the time and the distance");
        assert!(!d.press(at(1_400, 42.0), 500, 4.0), "a third press starts over");
        assert!(!d.press(at(2_000, 42.0), 500, 4.0), "too late");
        assert!(!d.press(at(2_100, 60.0), 500, 4.0), "too far");
        assert!(d.press(at(2_200, 61.0), 500, 4.0));
        assert!(!d.press(at(100, 61.0), 500, 4.0), "a clock that went back is no double-click");
    }

    #[test]
    fn title_text_is_light_on_dark_tints_and_dark_on_light_ones() {
        let rgba = |r, g, b| runtime_shared::color::Rgba { r, g, b, a: 255 };
        assert!(light_text_on(rgba(0x1e, 0x1e, 0x2e)), "a dark bar");
        assert!(light_text_on(rgba(0x3b, 0x5b, 0xdb)), "a saturated blue");
        assert!(!light_text_on(rgba(0xf4, 0xf4, 0xf5)), "a light bar");
        assert!(!light_text_on(rgba(0xff, 0xd4, 0x3b)), "a yellow");
    }
}
