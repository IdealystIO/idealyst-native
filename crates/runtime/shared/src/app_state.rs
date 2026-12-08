//! Host facts about the app's situation that app code reacts to: whether
//! the app has focus, whether it is visible, the user's reduce-motion
//! preference, what kind of pointer the device primarily has, whether
//! the user has interacted yet (browsers only allow sound after that),
//! and whether the platform's launch screen has given way to the app.
//!
//! ## Flow
//!
//! Backends observe the platform and call [`report`] with each change
//! (and once at boot with what they can read up front), then schedule
//! their usual post-event flush. The author surface lives per world in
//! `runtime_vocabulary::app_state` (`app_focused()`, `app_visible()`,
//! `reduce_motion()`, `primary_pointer()`, `user_activated()`): each
//! world's context (also `pointer_locked()`) seeds from [`current`] and
//! subscribes through
//! [`observe`].
//!
//! The thread-local value here is the single source of truth so a world
//! created after a report (a second world, an SSR request world) still
//! starts from the right value.
//!
//! ## The launch screen
//!
//! [`splash_dismissed`] has its own slot ([`report_splash_dismissed`],
//! [`observe_splash_dismissed`]) beside [`AppState`]: it is a one-way
//! launch event, not a situation that comes and goes. It starts `true`
//! (no platform splash: web, desktop, SSR, GPU, terminal). A backend whose
//! platform shows a launch screen until the app's first frame (iOS,
//! Android) reports `false` at boot, before the root build, and `true`
//! once that frame is on screen. After the first `true` a `false` is
//! ignored, so a re-created Activity or a second boot never re-arms it.
//!
//! ## Held values
//!
//! The Robot can hold `focused`, `visible` and `reduce_motion` at a value
//! whatever the platform reports ([`set_overrides`], the `set_app_state`
//! and `set_appearance` verbs): a test of what the app does when it
//! loses focus, goes to the background or the user asks for less motion,
//! the same on every backend. [`current`] is the platform's state with the
//! held values laid over it; the platform's own reports are kept and come
//! back when a value is released. The platform itself is not changed: a
//! held `visible: false` does not suspend the app or throttle its timers.
//!
//! ## Defaults
//!
//! [`AppState::default`] describes a desktop app in the foreground that
//! the user is already using: focused, visible, no reduced motion, fine
//! pointer, activated. A backend reports only what differs on its
//! platform (web reports `user_activated: false` at boot; phones report a
//! coarse pointer), so a backend that reports nothing still gives app code
//! sane answers.

use std::cell::RefCell;
use std::rc::Rc;

/// What kind of pointing device the user primarily has — the CSS
/// `(pointer: …)` media feature, on every platform.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum PointerKind {
    /// An accurate pointer: mouse, trackpad, stylus.
    #[default]
    Fine,
    /// An imprecise pointer: a finger on a touch screen. A "touch-only
    /// device" is one whose primary pointer is `Coarse`.
    Coarse,
    /// No pointing device at all (TV remote, keyboard-only).
    None,
}

/// A snapshot of the host facts. See the module docs for defaults.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AppState {
    /// The app's window has input focus (it is the active window / tab).
    pub focused: bool,
    /// The app is on screen (not a background tab, not minimized, not
    /// backgrounded on mobile).
    pub visible: bool,
    /// The user asked the OS for less motion.
    pub reduce_motion: bool,
    /// The device's primary pointer.
    pub primary_pointer: PointerKind,
    /// The user has interacted with the app (a press, click, or key) —
    /// on web this is when the browser starts allowing audio. Never goes
    /// back to `false`.
    pub user_activated: bool,
    /// The pointer is locked (see [`crate::pointer_input`]). Reported by
    /// the pointer dispatcher, not by backends directly.
    pub pointer_locked: bool,
}

impl Default for AppState {
    fn default() -> Self {
        AppState {
            focused: true,
            visible: true,
            reduce_motion: false,
            primary_pointer: PointerKind::Fine,
            user_activated: true,
            pointer_locked: false,
        }
    }
}

/// One change a backend reports.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AppStateChange {
    Focused(bool),
    Visible(bool),
    ReduceMotion(bool),
    PrimaryPointer(PointerKind),
    /// `false` only makes sense at boot (web, before any gesture); after
    /// the first `true` a later `false` is ignored — activation is sticky.
    UserActivated(bool),
    /// Sent by [`crate::pointer_input`] when the lock is granted or lost.
    PointerLocked(bool),
}

/// Values the Robot holds over the platform's reports (see the module
/// docs). `None` follows the platform.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Overrides {
    pub focused: Option<bool>,
    pub visible: Option<bool>,
    pub reduce_motion: Option<bool>,
}

impl Overrides {
    fn apply(self, mut state: AppState) -> AppState {
        if let Some(v) = self.focused {
            state.focused = v;
        }
        if let Some(v) = self.visible {
            state.visible = v;
        }
        if let Some(v) = self.reduce_motion {
            state.reduce_motion = v;
        }
        state
    }
}

type Observer = Rc<dyn Fn(&AppState)>;

runtime_tls::thread_local! {
    /// What app code sees: [`PLATFORM`] with [`OVERRIDES`] laid over it.
    static STATE: RefCell<AppState> = RefCell::new(AppState::default());
    /// What the platform last reported.
    static PLATFORM: RefCell<AppState> = RefCell::new(AppState::default());
    static OVERRIDES: std::cell::Cell<Overrides> = std::cell::Cell::new(Overrides::default());
    static OBSERVERS: RefCell<Vec<Observer>> = const { RefCell::new(Vec::new()) };
    /// Whether activation has been observed as `true` after a boot-time
    /// `false` — makes [`AppStateChange::UserActivated`] sticky.
    static ACTIVATED_ONCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// [`splash_dismissed`]'s value.
    static SPLASH_DISMISSED: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// Whether a `true` was reported — makes [`report_splash_dismissed`]
    /// one-way.
    static SPLASH_DISMISSED_ONCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SPLASH_OBSERVERS: RefCell<Vec<Rc<dyn Fn(bool)>>> = const { RefCell::new(Vec::new()) };
}

/// Whether the platform's launch screen has given way to the app's first
/// frame. `true` where there is no launch screen. See the module docs.
pub fn splash_dismissed() -> bool {
    SPLASH_DISMISSED.with(|s| s.get())
}

/// A backend reports its launch screen: `false` at boot (before the root
/// build) on a platform that shows one, `true` once the app's first frame
/// replaced it. A `false` after the first `true` is ignored. Notifies
/// [`observe_splash_dismissed`] observers on a change; then schedule the
/// backend's flush so world signals commit.
pub fn report_splash_dismissed(dismissed: bool) {
    if dismissed {
        SPLASH_DISMISSED_ONCE.with(|o| o.set(true));
    } else if SPLASH_DISMISSED_ONCE.with(|o| o.get()) {
        return;
    }
    if SPLASH_DISMISSED.with(|s| s.replace(dismissed)) == dismissed {
        return;
    }
    // Snapshot outside the borrow: an observer may register another.
    let observers: Vec<Rc<dyn Fn(bool)>> = SPLASH_OBSERVERS.with(|o| o.borrow().clone());
    for obs in observers {
        obs(dismissed);
    }
}

/// Start watching for the launch screen to go: report it as still up,
/// unless it was dismissed already (an earlier boot on this thread), and
/// return whether there is anything left to watch for. A backend whose
/// splash hand-off it detects itself calls this at boot, before the first
/// build, and reports `true` when the hand-off comes.
///
/// Not "is it dismissed now?": the value starts `true` (no platform
/// splash), so a backend that asked that first would never report the
/// splash at all.
pub fn begin_splash_watch() -> bool {
    report_splash_dismissed(false);
    !splash_dismissed()
}

/// Subscribe to [`report_splash_dismissed`] changes (called by the
/// per-world context). Observers live for the thread, as [`observe`]'s.
pub fn observe_splash_dismissed(f: impl Fn(bool) + 'static) {
    SPLASH_OBSERVERS.with(|o| o.borrow_mut().push(Rc::new(f)));
}

/// The current host facts.
pub fn current() -> AppState {
    STATE.with(|s| *s.borrow())
}

/// Apply one change from a backend and notify observers if anything
/// actually changed. Call from the platform callback; then schedule the
/// backend's flush so world signals commit. A value [`set_overrides`]
/// holds does not move; the report is kept for its release.
pub fn report(change: AppStateChange) {
    PLATFORM.with(|s| {
        let mut s = s.borrow_mut();
        match change {
            AppStateChange::Focused(v) => s.focused = v,
            AppStateChange::Visible(v) => s.visible = v,
            AppStateChange::ReduceMotion(v) => s.reduce_motion = v,
            AppStateChange::PrimaryPointer(v) => s.primary_pointer = v,
            AppStateChange::PointerLocked(v) => s.pointer_locked = v,
            AppStateChange::UserActivated(v) => {
                if v {
                    ACTIVATED_ONCE.with(|a| a.set(true));
                    s.user_activated = true;
                } else if !ACTIVATED_ONCE.with(|a| a.get()) {
                    s.user_activated = false;
                }
            }
        }
    });
    publish();
}

/// Hold `focused`, `visible` and `reduce_motion` at the given values, or
/// release them (`None`), replacing whatever was held before. Observers
/// hear the change when what app code sees moves; then settle the world
/// so its signals commit.
pub fn set_overrides(overrides: Overrides) {
    OVERRIDES.with(|o| o.set(overrides));
    publish();
}

/// The values [`set_overrides`] holds.
pub fn overrides() -> Overrides {
    OVERRIDES.with(|o| o.get())
}

/// Lay the held values over the platform's state and notify observers if
/// what app code sees changed.
fn publish() {
    let next = OVERRIDES.with(|o| o.get()).apply(PLATFORM.with(|p| *p.borrow()));
    if STATE.with(|s| s.replace(next)) == next {
        return;
    }
    let state = next;
    // Snapshot outside the borrow: an observer may register another.
    let observers: Vec<Observer> = OBSERVERS.with(|o| o.borrow().clone());
    for obs in observers {
        obs(&state);
    }
}

/// Subscribe to changes (called by the per-world context). Observers live
/// for the thread; a world's observer writes through signal handles,
/// which are inert once that world is gone.
pub fn observe(f: impl Fn(&AppState) + 'static) {
    OBSERVERS.with(|o| o.borrow_mut().push(Rc::new(f)));
}

/// Reset to defaults and drop observers. Test isolation only.
#[doc(hidden)]
pub fn reset_for_tests() {
    STATE.with(|s| *s.borrow_mut() = AppState::default());
    PLATFORM.with(|s| *s.borrow_mut() = AppState::default());
    OVERRIDES.with(|o| o.set(Overrides::default()));
    OBSERVERS.with(|o| o.borrow_mut().clear());
    ACTIVATED_ONCE.with(|a| a.set(false));
    SPLASH_DISMISSED.with(|s| s.set(true));
    SPLASH_DISMISSED_ONCE.with(|o| o.set(false));
    SPLASH_OBSERVERS.with(|o| o.borrow_mut().clear());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn report_updates_and_notifies_only_on_change() {
        reset_for_tests();
        let calls = Rc::new(Cell::new(0));
        let c = calls.clone();
        observe(move |_| c.set(c.get() + 1));
        report(AppStateChange::Focused(true)); // already true
        assert_eq!(calls.get(), 0);
        report(AppStateChange::Focused(false));
        assert!(!current().focused);
        assert_eq!(calls.get(), 1);
        report(AppStateChange::PrimaryPointer(PointerKind::Coarse));
        assert_eq!(current().primary_pointer, PointerKind::Coarse);
        assert_eq!(calls.get(), 2);
    }

    /// The Robot holds a value; the platform's reports underneath are
    /// kept and come back on release, and a held field ignores them.
    #[test]
    fn a_held_value_survives_platform_reports_and_releases_to_the_latest() {
        reset_for_tests();
        let heard: Rc<RefCell<Vec<AppState>>> = Rc::default();
        let sink = heard.clone();
        observe(move |s| sink.borrow_mut().push(*s));

        set_overrides(Overrides { focused: Some(false), reduce_motion: Some(true), ..Default::default() });
        assert!(!current().focused);
        assert!(current().reduce_motion);
        assert!(current().visible, "an unheld field follows the platform");

        report(AppStateChange::Focused(true));
        report(AppStateChange::ReduceMotion(false));
        assert!(!current().focused, "a platform report must not undo a held value");
        assert!(current().reduce_motion);
        report(AppStateChange::Visible(false));
        assert!(!current().visible, "an unheld field still takes reports");

        report(AppStateChange::Focused(false)); // the user switched away meanwhile
        set_overrides(Overrides::default());
        assert!(!current().focused, "release returns to the platform's latest report");
        assert!(!current().reduce_motion);
        assert_eq!(overrides(), Overrides::default());
        // Held, then the visible report, then the release (reduce_motion back to false).
        assert_eq!(heard.borrow().len(), 3, "only changes app code sees are heard: {:?}", heard.borrow());
        reset_for_tests();
    }

    #[test]
    fn user_activation_is_sticky() {
        reset_for_tests();
        report(AppStateChange::UserActivated(false)); // web boot
        assert!(!current().user_activated);
        report(AppStateChange::UserActivated(true)); // first gesture
        assert!(current().user_activated);
        report(AppStateChange::UserActivated(false));
        assert!(current().user_activated, "activation never reverts");
    }

    /// No launch screen (web, desktop, SSR, GPU, terminal, mocks): the
    /// app is past it from the start, with no backend report.
    #[test]
    fn splash_is_dismissed_from_the_start_without_a_report() {
        reset_for_tests();
        assert!(splash_dismissed());
    }

    /// A phone backend arms it at boot and releases it on the first frame;
    /// it never re-arms (a re-created Activity, a second boot).
    /// Regression: the iOS watch asked "is it dismissed now?" before
    /// starting, which is `true` from the start, so it never started and
    /// `splash_dismissed()` read `true` through the launch screen.
    #[test]
    fn regression_a_splash_watch_starts_on_a_fresh_boot() {
        reset_for_tests();
        assert!(begin_splash_watch(), "a fresh boot has a splash to watch");
        assert!(!splash_dismissed(), "the splash reads as up until its hand-off");
        report_splash_dismissed(true);
        assert!(!begin_splash_watch(), "nothing left to watch after a dismissal");
        assert!(splash_dismissed());
        reset_for_tests();
    }

    #[test]
    fn splash_dismissal_is_one_way_and_notifies_on_change() {
        reset_for_tests();
        let heard: Rc<RefCell<Vec<bool>>> = Rc::default();
        let sink = heard.clone();
        observe_splash_dismissed(move |d| sink.borrow_mut().push(d));

        report_splash_dismissed(false);
        assert!(!splash_dismissed());
        report_splash_dismissed(true);
        assert!(splash_dismissed());
        report_splash_dismissed(true);
        report_splash_dismissed(false);
        assert!(splash_dismissed(), "a dismissed splash never comes back");
        assert_eq!(*heard.borrow(), vec![false, true], "only changes are heard");
        reset_for_tests();
    }
}
