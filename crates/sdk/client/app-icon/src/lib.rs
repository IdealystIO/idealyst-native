//! The app's icon where the system shows it, changed while the app runs: a
//! **badge** on it, a **progress bar** across it, a **replacement image**,
//! and a request for the reader's **attention**.
//!
//! ```ignore
//! // From anywhere on the UI thread.
//! app_icon::set_badge(Some(app_icon::Badge::Count(3)));
//!
//! // In a component: while it is mounted, the badge follows the signal.
//! app_icon::use_badge(rx!(unread.get().map(app_icon::Badge::Count)));
//!
//! // A new icon from RGBA pixels; `None` puts the built icon back.
//! app_icon::set_icon(Some(app_icon::Icon::from_rgba(64, 64, pixels)));
//! ```
//!
//! | | Badge | Dot badge | Icon | Progress | Attention |
//! |---|---|---|---|---|
//! | macOS (AppKit and the GPU host) | dock badge | an empty dock badge | dock icon | a bar on the dock icon | dock bounce |
//! | Windows | taskbar overlay the crate draws ([`set_badge_image`] replaces it) | overlay | window and taskbar icon | taskbar progress | taskbar flash |
//! | Linux | launcher count (`LauncherEntry`: KDE, Plank, Dash to Dock) | — | — | launcher progress (same docks) | — |
//! | iOS | home-screen count | — | — | — | — |
//! | web | `navigator.setAppBadge` (installed web apps) | ✅ | favicon | — | — |
//! | Android, others | — | — | — | — | — |
//!
//! Every call does nothing where the table has a dash, and [`is_supported`]
//! says so, so an app never needs to know which platform it is on.
//!
//! - **A count of zero is no badge**, the same as `None`, on every platform.
//! - **Badges stack.** The last mounted [`use_badge`] shows; when it
//!   unmounts, the one before it does, and with none the [`set_badge`] value.
//!   Progress stacks the same way.
//! - **Attention** does nothing while the app is the one in front.
//! - **Linux** shows the count and progress only on a dock that reads
//!   `com.canonical.Unity.LauncherEntry`; stock GNOME shows neither, and no
//!   dock can be detected, so [`is_supported`] cannot tell.
//! - **iOS** shows a count only once the app has badge permission, which the
//!   `notifications` SDK asks for.
//! - **The icon** is not kept after the app quits; the next launch shows the
//!   built one.
//!
//! Call on the UI thread. Design: `docs/proposals/desktop-chrome-sdk.md`.

#![deny(missing_docs)]

mod labels;
#[cfg(any(test, target_os = "windows"))]
mod overlay;
mod policy;

pub use labels::{app_icon_labels, install_app_icon_labels, AppIconLabels};

use std::cell::RefCell;

use policy::{Policy, Progress};
use runtime_core::{effect, Reactive};

// Tests record what the platform would be told, so they never touch a real
// dock or taskbar.
#[cfg(all(not(test), target_os = "linux"))]
#[path = "linux.rs"]
mod backend;
#[cfg(test)]
#[path = "recording.rs"]
mod backend;
#[cfg(all(not(test), target_os = "macos"))]
#[path = "macos.rs"]
mod backend;
#[cfg(all(not(test), target_os = "windows"))]
#[path = "windows.rs"]
mod backend;
#[cfg(all(not(test), target_os = "ios"))]
#[path = "ios.rs"]
mod backend;
#[cfg(all(not(test), target_arch = "wasm32"))]
#[path = "web.rs"]
mod backend;
#[cfg(all(
    not(test),
    not(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux",
        target_os = "ios",
        target_arch = "wasm32"
    ))
))]
#[path = "unsupported.rs"]
mod backend;

/// A badge on the app's icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Badge {
    /// A number. Zero shows no badge.
    Count(u32),
    /// A mark with no number.
    Dot,
}

/// An image for the app's icon: `width × height` pixels, RGBA, 8 bits a
/// channel, not premultiplied, rows top to bottom. Square, and at least as
/// large as the platform shows it (the dock draws up to 1024 px), looks best.
#[derive(Clone, PartialEq, Eq)]
pub struct Icon {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Icon {
    /// An icon from RGBA pixels.
    ///
    /// # Panics
    ///
    /// When `rgba` is not `width × height × 4` bytes, or a side is zero.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Self {
        assert!(width > 0 && height > 0, "app_icon::Icon: a side is zero ({width}×{height})");
        assert_eq!(
            rgba.len() as u64,
            u64::from(width) * u64::from(height) * 4,
            "app_icon::Icon: {width}×{height} RGBA needs {} bytes",
            u64::from(width) * u64::from(height) * 4
        );
        Self { width, height, rgba }
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The pixels, RGBA.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
}

impl std::fmt::Debug for Icon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Icon({}×{})", self.width, self.height)
    }
}

/// A capability [`is_supported`] answers for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Capability {
    /// [`Badge::Count`].
    Badge,
    /// [`Badge::Dot`].
    BadgeDot,
    /// [`set_icon`].
    Icon,
    /// [`set_badge_image`]: the platform shows a badge as an image the app
    /// may replace (Windows).
    BadgeImage,
    /// [`set_progress`] / [`use_progress`].
    Progress,
    /// [`request_attention`].
    Attention,
}

/// How long [`request_attention`] asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Attention {
    /// Once: the dock icon bounces once, the taskbar button flashes once.
    Once,
    /// Until the reader brings the app to the front.
    UntilFocused,
}

/// Whether this run can show `capability`. `false` means the calls for it do
/// nothing.
///
/// It answers for the run, not the platform: a browser without the Badging
/// API answers `false` for the badge. Where the platform also needs
/// permission or installation (iOS badge permission; a web app installed as
/// one), it answers `true` and the badge shows once that is given.
pub fn is_supported(capability: Capability) -> bool {
    !renders_on_a_server() && backend::supports(capability)
}

runtime_tls::thread_local! {
    static POLICY: RefCell<Policy> = RefCell::new(Policy::default());
    static PROGRESS: RefCell<Progress> = RefCell::new(Progress::default());
}

/// Run `f` on this thread's policy, then tell the platform what changed.
fn update<R>(f: impl FnOnce(&mut Policy) -> R) -> R {
    let (out, call) = POLICY.with(|p| {
        let mut p = p.borrow_mut();
        let out = f(&mut p);
        (out, p.take_call())
    });
    // Outside the borrow: a platform call may re-enter.
    if let Some(badge) = call {
        if !renders_on_a_server() {
            backend::set_badge(badge);
        }
    }
    out
}

/// Show `badge` on the app's icon, or none. A mounted [`use_badge`] shows
/// over it until it unmounts.
pub fn set_badge(badge: Option<Badge>) {
    update(|p| p.set(badge));
}

/// Show `badge` while the calling component's scope is alive. `badge` is an
/// `Option<Badge>`, a signal, a memo or an `rx!`.
///
/// Call it in a component body, like an effect.
pub fn use_badge(badge: impl Into<Reactive<Option<Badge>>>) {
    let badge = badge.into();
    // Owned by the effect, so the scope's teardown drops it and releases it.
    let hold: RefCell<Option<BadgeHold>> = RefCell::new(None);
    effect!({
        let badge = badge.get();
        let mut hold = hold.borrow_mut();
        match hold.as_ref() {
            Some(h) => update(|p| p.update(h.0, badge)),
            None => *hold = Some(BadgeHold(update(|p| p.hold(badge)))),
        }
    });
}

/// A [`use_badge`] hold; dropping it releases it.
struct BadgeHold(u64);

impl Drop for BadgeHold {
    fn drop(&mut self) {
        let id = self.0;
        update(|p| p.release(id));
    }
}

/// Run `f` on this thread's progress, then tell the platform what changed.
fn update_progress<R>(f: impl FnOnce(&mut Progress) -> R) -> R {
    let (out, call) = PROGRESS.with(|p| {
        let mut p = p.borrow_mut();
        let out = f(&mut p);
        (out, p.take_call())
    });
    if let Some(fraction) = call {
        if !renders_on_a_server() {
            backend::set_progress(fraction);
        }
    }
    out
}

/// Show a progress bar on the app's icon at `fraction` (`0.0..=1.0`, clamped),
/// or hide it with `None`. A mounted [`use_progress`] shows over it until it
/// unmounts.
pub fn set_progress(fraction: Option<f32>) {
    update_progress(|p| p.set(fraction));
}

/// Show `fraction` on the app's icon while the calling component's scope is
/// alive: an `Option<f32>`, a signal, a memo or an `rx!`.
///
/// Call it in a component body, like an effect.
pub fn use_progress(fraction: impl Into<Reactive<Option<f32>>>) {
    let fraction = fraction.into();
    let hold: RefCell<Option<ProgressHold>> = RefCell::new(None);
    effect!({
        let fraction = fraction.get();
        let mut hold = hold.borrow_mut();
        match hold.as_ref() {
            Some(h) => update_progress(|p| p.update(h.0, fraction)),
            None => *hold = Some(ProgressHold(update_progress(|p| p.hold(fraction)))),
        }
    });
}

/// A [`use_progress`] hold; dropping it releases it.
struct ProgressHold(u64);

impl Drop for ProgressHold {
    fn drop(&mut self) {
        let id = self.0;
        update_progress(|p| p.release(id));
    }
}

/// Ask for the reader's attention: the dock icon bounces, the taskbar button
/// flashes. Nothing happens while the app is the one in front.
pub fn request_attention(kind: Attention) {
    if renders_on_a_server() || backend::is_focused() {
        return;
    }
    backend::request_attention(kind);
}

/// Draw every badge with `image` in place of the crate's own, or go back to
/// the crate's with `None`. For a platform that shows a badge as an image
/// laid over the icon (Windows, where it shows at the small-icon size, 16 px
/// at 100%); elsewhere the system draws the badge and this does nothing (see
/// [`Capability::BadgeImage`]). The badge's words still describe it.
pub fn set_badge_image(image: Option<Icon>) {
    if !renders_on_a_server() {
        backend::set_badge_image(image);
    }
}

/// Replace the app's icon with `icon`, or put the built icon back with
/// `None`.
pub fn set_icon(icon: Option<Icon>) {
    if !renders_on_a_server() {
        backend::set_icon(icon.as_ref());
    }
}

/// A native process rendering for the web is a server: the icon that shows is
/// the browser's, not its own.
fn renders_on_a_server() -> bool {
    cfg!(not(target_arch = "wasm32")) && runtime_shared::host::platform() == runtime_shared::host::Platform::Web
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use host_mock::Harness;
    use runtime_core::{signal, ui, Element, Signal};
    use std::cell::Cell;
    use std::rc::Rc;

    fn reset() {
        runtime_shared::backend::install_current_platform(runtime_shared::host::Platform::MacOs);
        POLICY.with(|p| *p.borrow_mut() = Policy::default());
        PROGRESS.with(|p| *p.borrow_mut() = Progress::default());
        backend::reset();
    }

    #[runtime_core::component]
    fn Badged(badge: Signal<Option<Badge>>) -> Element {
        use_badge(badge);
        ui! { view {} }
    }

    #[test]
    fn set_badge_tells_the_platform_once_per_change() {
        reset();
        set_badge(Some(Badge::Count(3)));
        set_badge(Some(Badge::Count(3)));
        set_badge(Some(Badge::Count(0)));
        set_badge(None);
        set_badge(Some(Badge::Dot));
        assert_eq!(backend::badges(), vec![Some(Badge::Count(3)), None, Some(Badge::Dot)]);
    }

    /// Two mounted badges: the later one shows, follows its signal, and
    /// gives way to the earlier one and then the set badge as they unmount.
    #[test]
    fn mounted_badges_stack_and_their_scope_owns_them() {
        reset();
        host_mock::pump::install_scheduler();
        set_badge(Some(Badge::Count(1)));
        let h = Harness::new();
        type Out = (Signal<bool>, Signal<bool>, Signal<Option<Badge>>);
        let out: Rc<Cell<Option<Out>>> = Rc::default();
        let tree = {
            let out = out.clone();
            h.world.enter(move || {
                let (first, second) = (signal(true), signal(true));
                let (a, b) = (signal(Some(Badge::Dot)), signal(Some(Badge::Count(5))));
                out.set(Some((first, second, b)));
                ui! {
                    view {
                        if first.get() {
                            Badged(badge = a)
                        }
                        if second.get() {
                            Badged(badge = b)
                        }
                    }
                }
            })
        };
        let _realized = h.mount(tree);
        h.flush();
        let (first, second, b) = out.get().expect("built");
        let shown = || POLICY.with(|p| p.borrow().shown());
        let set = |f: &dyn Fn()| {
            h.world.enter(f);
            h.flush();
        };
        assert_eq!(shown(), Some(Badge::Count(5)), "the later mount shows");
        set(&|| b.set(Some(Badge::Count(6))));
        assert_eq!(shown(), Some(Badge::Count(6)), "it follows its signal");
        set(&|| second.set(false));
        assert_eq!(shown(), Some(Badge::Dot), "the earlier one shows once it unmounts");
        set(&|| first.set(false));
        assert_eq!(shown(), Some(Badge::Count(1)), "then the set badge");
        assert_eq!(POLICY.with(|p| p.borrow().holds()), 0, "every hold released");
        assert_eq!(backend::badges().last(), Some(&Some(Badge::Count(1))));
    }

    #[runtime_core::component]
    fn Progressing(fraction: Signal<Option<f32>>) -> Element {
        use_progress(fraction);
        ui! { view {} }
    }

    /// The set progress shows until a mounted one does, which follows its
    /// signal and gives the set one back when it unmounts.
    #[test]
    fn progress_tells_the_platform_and_a_mounted_one_owns_its_scope() {
        reset();
        host_mock::pump::install_scheduler();
        set_progress(Some(0.1));
        let h = Harness::new();
        let out: Rc<Cell<Option<(Signal<bool>, Signal<Option<f32>>)>>> = Rc::default();
        let tree = {
            let out = out.clone();
            h.world.enter(move || {
                let (on, f) = (signal(true), signal(Some(0.5)));
                out.set(Some((on, f)));
                ui! {
                    view {
                        if on.get() {
                            Progressing(fraction = f)
                        }
                    }
                }
            })
        };
        let _realized = h.mount(tree);
        h.flush();
        let (on, f) = out.get().expect("built");
        h.world.enter(|| f.set(Some(0.75)));
        h.flush();
        h.world.enter(|| on.set(false));
        h.flush();
        assert_eq!(backend::progress(), vec![Some(0.1), Some(0.5), Some(0.75), Some(0.1)]);
        assert_eq!(PROGRESS.with(|p| p.borrow().holds()), 0);
    }

    #[test]
    fn attention_is_asked_for_only_while_the_app_is_behind() {
        reset();
        backend::set_focused(true);
        request_attention(Attention::Once);
        assert!(backend::attention().is_empty(), "in front: nothing to ask");
        backend::set_focused(false);
        request_attention(Attention::UntilFocused);
        assert_eq!(backend::attention(), vec![Attention::UntilFocused]);
    }

    #[test]
    fn set_icon_hands_the_pixels_over_and_none_restores() {
        reset();
        let icon = Icon::from_rgba(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 128]);
        set_icon(Some(icon.clone()));
        set_icon(None);
        assert_eq!(backend::icons(), vec![Some(icon), None]);
    }

    #[test]
    fn set_badge_image_hands_the_image_over() {
        reset();
        let image = Icon::from_rgba(1, 1, vec![0, 0, 0, 255]);
        set_badge_image(Some(image.clone()));
        set_badge_image(None);
        assert_eq!(backend::badge_images(), vec![Some(image), None]);
    }

    #[test]
    #[should_panic(expected = "needs 16 bytes")]
    fn an_icon_with_the_wrong_byte_count_is_refused() {
        Icon::from_rgba(2, 2, vec![0; 15]);
    }

    #[test]
    fn a_server_render_tells_the_platform_nothing() {
        reset();
        runtime_shared::backend::install_current_platform(runtime_shared::host::Platform::Web);
        assert!(!is_supported(Capability::Badge));
        set_badge(Some(Badge::Count(4)));
        set_icon(None);
        assert!(backend::badges().is_empty());
        assert!(backend::icons().is_empty());
    }
}
