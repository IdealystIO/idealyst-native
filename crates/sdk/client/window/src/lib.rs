//! The app's **main window**, changed while the app runs: its title, the
//! document it shows, its size limits, whether it resizes, its level, and
//! minimise / maximise / restore.
//!
//! ```ignore
//! // In a component: while it is mounted, the title follows the signal.
//! window::use_title(rx!(format!("{} — Notes", doc.get().name)));
//! window::use_edited(rx!(doc.get().dirty));
//!
//! // From anywhere on the UI thread.
//! window::set_size_limits(Some(window::Size::new(640.0, 480.0)), None);
//! window::set_always_on_top(true);
//! ```
//!
//! | | macOS (AppKit and GPU) | Windows (Win32 and GPU) | Linux (GTK) | web |
//! |---|---|---|---|---|
//! | Title | ✅ | ✅ | ✅ | `document.title` |
//! | Represented file | ✅ proxy icon, ⌘-click path | — | — | — |
//! | Edited dot | ✅ | — | — | — |
//! | Minimum size | ✅ | ✅ | ✅ | — |
//! | Maximum size | ✅ | ✅ | — | — |
//! | Resizable | ✅ | ✅ | ✅ | — |
//! | Always on top | ✅ | ✅ | — | — |
//! | Full screen | ✅ | ✅ | ✅ | ✅ (Fullscreen API) |
//! | Minimise / maximise / restore | ✅ | ✅ | ✅ | — |
//!
//! Phones, the terminal and ESP have no window to change: every call does
//! nothing there. [`is_supported`] answers for this run, so an app never
//! needs to know its platform.
//!
//! - **Titles and the edited dot stack.** The last mounted [`use_title`]
//!   shows; when it unmounts the one before it does, and with none the
//!   [`set_title`] value. With nothing set at all the window keeps the title
//!   it last showed.
//! - **Sizes are the content's**, in logical pixels: what the app lays out
//!   in, without the title bar or the frame. A limit takes effect at once: a
//!   window outside it is resized into it.
//! - **On the GPU host's simulator skins** the skin owns the size, so size
//!   limits and resizable are refused there.
//!
//! Call on the UI thread. Design: `docs/proposals/desktop-chrome-sdk.md`.

#![deny(missing_docs)]

mod policy;

use std::cell::RefCell;
use std::path::PathBuf;

use policy::{Limits, Stack};
use runtime_core::{effect, Reactive};

// Tests record what the platform would be told, so they never touch a real
// window.
#[cfg(test)]
#[path = "recording.rs"]
mod backend;
#[cfg(all(not(test), target_os = "macos"))]
#[path = "macos.rs"]
mod backend;
#[cfg(all(not(test), target_os = "windows"))]
#[path = "windows.rs"]
mod backend;
#[cfg(all(not(test), target_os = "linux"))]
#[path = "linux.rs"]
mod backend;
#[cfg(all(not(test), target_arch = "wasm32"))]
#[path = "web.rs"]
mod backend;
#[cfg(all(
    not(test),
    not(any(target_os = "macos", target_os = "windows", target_os = "linux", target_arch = "wasm32"))
))]
#[path = "unsupported.rs"]
mod backend;

/// A content size, in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    /// Width, logical px.
    pub width: f32,
    /// Height, logical px.
    pub height: f32,
}

impl Size {
    /// A size `width × height`, logical px.
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }
}

/// A capability [`is_supported`] answers for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Capability {
    /// [`set_title`] / [`use_title`].
    Title,
    /// [`set_represented_file`].
    RepresentedFile,
    /// [`set_edited`] / [`use_edited`].
    Edited,
    /// The minimum of [`set_size_limits`].
    SizeLimits,
    /// The maximum of [`set_size_limits`].
    MaxSize,
    /// [`set_resizable`].
    Resizable,
    /// [`set_always_on_top`].
    AlwaysOnTop,
    /// [`set_fullscreen`].
    Fullscreen,
    /// [`minimize`], [`maximize`], [`restore`].
    MinimizeMaximize,
}

/// Whether this run can do `capability`. `false` means the calls for it do
/// nothing. It answers for the run: before the host has made its window,
/// and on a host with none, the window capabilities answer `false`.
pub fn is_supported(capability: Capability) -> bool {
    if renders_on_a_server() {
        return false;
    }
    match capability {
        Capability::Fullscreen => runtime_shared::host::has_fullscreen_setter(),
        other => backend::supports(other),
    }
}

/// Enter or leave full screen: [`runtime_shared::host::set_fullscreen`],
/// here so the window's controls are in one place.
pub use runtime_shared::host::set_fullscreen;

struct State {
    title: Stack<String>,
    edited: Stack<bool>,
    represented: Option<PathBuf>,
    limits: Limits,
}

impl Default for State {
    fn default() -> Self {
        Self {
            title: Stack::new(),
            edited: Stack::with_base(false),
            represented: None,
            limits: Limits::default(),
        }
    }
}

runtime_tls::thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// What one state change asks of the platform.
enum Call {
    Title(String),
    Edited(bool),
}

/// Run `f` on this thread's state, then tell the platform what changed.
fn update<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let (out, calls) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let out = f(&mut s);
        let mut calls = Vec::new();
        if let Some(t) = s.title.take_call() {
            calls.push(Call::Title(t));
        }
        if let Some(e) = s.edited.take_call() {
            calls.push(Call::Edited(e));
        }
        (out, calls)
    });
    // Outside the borrow: a platform call may re-enter (a title change
    // delivers a window message on Windows).
    if !renders_on_a_server() {
        for call in calls {
            match call {
                Call::Title(t) => backend::set_title(&t),
                Call::Edited(e) => backend::set_edited(e),
            }
        }
    }
    out
}

/// A scope-owned hold on one of the stacks; dropping it releases it.
struct Hold {
    id: u64,
    release: fn(&mut State, u64),
}

impl Drop for Hold {
    fn drop(&mut self) {
        let (id, release) = (self.id, self.release);
        update(|s| release(s, id));
    }
}

/// Show `title` in the window's title bar (the tab's title on the web). A
/// mounted [`use_title`] shows over it until it unmounts.
pub fn set_title(title: impl Into<String>) {
    let title = title.into();
    update(|s| s.title.set(title));
}

/// Show `title` while the calling component's scope is alive. `title` is a
/// `String`, a signal, a memo or an `rx!`.
///
/// Call it in a component body, like an effect.
pub fn use_title(title: impl Into<Reactive<String>>) {
    let title = title.into();
    // Owned by the effect, so the scope's teardown drops it and releases it.
    let hold: RefCell<Option<Hold>> = RefCell::new(None);
    effect!({
        let title = title.get();
        let mut hold = hold.borrow_mut();
        match hold.as_ref() {
            Some(h) => update(|s| s.title.update(h.id, title)),
            None => {
                let id = update(|s| s.title.hold(title));
                *hold = Some(Hold { id, release: |s, id| s.title.release(id) });
            }
        }
    });
}

/// Mark the window's document as having unsaved changes (the dot in the
/// close button on macOS). A mounted [`use_edited`] shows over it until it
/// unmounts.
pub fn set_edited(edited: bool) {
    update(|s| s.edited.set(edited));
}

/// Mark the document edited while the calling component's scope is alive,
/// following `edited`: a `bool`, a signal, a memo or an `rx!`.
///
/// Call it in a component body, like an effect.
pub fn use_edited(edited: impl Into<Reactive<bool>>) {
    let edited = edited.into();
    let hold: RefCell<Option<Hold>> = RefCell::new(None);
    effect!({
        let edited = edited.get();
        let mut hold = hold.borrow_mut();
        match hold.as_ref() {
            Some(h) => update(|s| s.edited.update(h.id, edited)),
            None => {
                let id = update(|s| s.edited.hold(edited));
                *hold = Some(Hold { id, release: |s, id| s.edited.release(id) });
            }
        }
    });
}

/// The file the window shows, or none: on macOS the title bar gets the
/// file's icon, which drags the file, and ⌘-click shows its path.
pub fn set_represented_file(path: Option<PathBuf>) {
    let changed = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let changed = s.represented != path;
        s.represented = path.clone();
        changed
    });
    if changed && !renders_on_a_server() {
        backend::set_represented_file(path.as_deref());
    }
}

/// The smallest and largest the window's content may be, in logical px;
/// `None` lifts that limit. A window outside the limits is resized into
/// them at once. A maximum smaller than the minimum gives way to the
/// minimum.
pub fn set_size_limits(min: Option<Size>, max: Option<Size>) {
    let limits = Limits { min, max };
    let changed = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let changed = s.limits != limits;
        s.limits = limits;
        changed
    });
    if changed && !renders_on_a_server() {
        backend::set_size_limits(limits);
    }
}

/// Whether the reader may resize the window (by its edges, and by the
/// maximise button where it has one).
pub fn set_resizable(resizable: bool) {
    if !renders_on_a_server() {
        backend::set_resizable(resizable);
    }
}

/// Keep the window above other apps' windows, or not.
pub fn set_always_on_top(on: bool) {
    if !renders_on_a_server() {
        backend::set_always_on_top(on);
    }
}

/// Minimise the window to the dock or taskbar.
pub fn minimize() {
    if !renders_on_a_server() {
        backend::minimize();
    }
}

/// Maximise the window (macOS: zoom it to fill the screen).
pub fn maximize() {
    if !renders_on_a_server() {
        backend::maximize();
    }
}

/// Bring a minimised window back, or else return a maximised one to its
/// size before.
pub fn restore() {
    if !renders_on_a_server() {
        backend::restore();
    }
}

/// A native process rendering for the web is a server: the window that
/// shows is the browser's, not its own.
fn renders_on_a_server() -> bool {
    cfg!(not(target_arch = "wasm32")) && runtime_shared::host::platform() == runtime_shared::host::Platform::Web
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use backend::Told;
    use host_mock::Harness;
    use runtime_core::{signal, ui, Element, Signal};
    use std::cell::Cell;
    use std::rc::Rc;

    fn reset() {
        runtime_shared::backend::install_current_platform(runtime_shared::host::Platform::MacOs);
        STATE.with(|s| *s.borrow_mut() = State::default());
        backend::reset();
    }

    #[runtime_core::component]
    fn Titled(title: Signal<String>, edited: Signal<bool>) -> Element {
        use_title(title);
        use_edited(edited);
        ui! { view {} }
    }

    #[test]
    fn set_title_tells_the_platform_once_per_change() {
        reset();
        set_title("Notes");
        set_title("Notes");
        set_title("Notes — draft");
        assert_eq!(backend::told(), vec![Told::Title("Notes".into()), Told::Title("Notes — draft".into())]);
    }

    /// Two mounted titles: the later one shows and follows its signal, then
    /// gives way to the earlier one and to the set title as they unmount.
    /// The edited dot stacks the same way and returns to clean.
    #[test]
    fn mounted_titles_and_edited_dots_stack_and_their_scope_owns_them() {
        reset();
        host_mock::pump::install_scheduler();
        set_title("App");
        let h = Harness::new();
        type Out = (Signal<bool>, Signal<bool>, Signal<String>, Signal<bool>);
        let out: Rc<Cell<Option<Out>>> = Rc::default();
        let tree = {
            let out = out.clone();
            h.world.enter(move || {
                let (first, second) = (signal(true), signal(true));
                let (a, b) = (signal("Inbox".to_string()), signal("Draft".to_string()));
                let (clean, dirty) = (signal(false), signal(true));
                out.set(Some((first, second, b, dirty)));
                ui! {
                    view {
                        if first.get() {
                            Titled(title = a, edited = clean)
                        }
                        if second.get() {
                            Titled(title = b, edited = dirty)
                        }
                    }
                }
            })
        };
        let _realized = h.mount(tree);
        h.flush();
        let (first, second, b, dirty) = out.get().expect("built");
        let shown = || STATE.with(|s| (s.borrow().title.shown(), s.borrow().edited.shown()));
        let set = |f: &dyn Fn()| {
            h.world.enter(f);
            h.flush();
        };
        assert_eq!(shown(), (Some("Draft".into()), Some(true)), "the later mount shows");
        set(&|| b.set("Draft 2".to_string()));
        set(&|| dirty.set(false));
        assert_eq!(shown(), (Some("Draft 2".into()), Some(false)), "it follows its signals");
        set(&|| dirty.set(true));
        set(&|| second.set(false));
        assert_eq!(shown(), (Some("Inbox".into()), Some(false)), "the earlier one shows once it unmounts");
        set(&|| first.set(false));
        assert_eq!(shown(), (Some("App".into()), Some(false)), "then the set title, and clean");
        assert_eq!(STATE.with(|s| s.borrow().title.holds() + s.borrow().edited.holds()), 0);
        let told = backend::told();
        assert_eq!(told.last(), Some(&Told::Title("App".into())));
        assert!(told.contains(&Told::Edited(true)) && told.contains(&Told::Edited(false)));
    }

    #[test]
    fn limits_and_the_represented_file_are_told_once_per_change() {
        reset();
        let min = Some(Size::new(640.0, 480.0));
        set_size_limits(min, None);
        set_size_limits(min, None);
        set_represented_file(Some(PathBuf::from("/tmp/a.txt")));
        set_represented_file(Some(PathBuf::from("/tmp/a.txt")));
        set_represented_file(None);
        assert_eq!(
            backend::told(),
            vec![
                Told::Limits(Limits { min, max: None }),
                Told::Represented(Some(PathBuf::from("/tmp/a.txt"))),
                Told::Represented(None),
            ]
        );
    }

    #[test]
    fn the_window_controls_reach_the_platform() {
        reset();
        set_resizable(false);
        set_always_on_top(true);
        minimize();
        maximize();
        restore();
        assert_eq!(
            backend::told(),
            vec![Told::Resizable(false), Told::OnTop(true), Told::Minimize, Told::Maximize, Told::Restore]
        );
    }

    #[test]
    fn a_server_render_tells_the_platform_nothing() {
        reset();
        runtime_shared::backend::install_current_platform(runtime_shared::host::Platform::Web);
        assert!(!is_supported(Capability::Title));
        set_title("SSR");
        set_resizable(false);
        minimize();
        assert!(backend::told().is_empty());
    }

    #[test]
    fn full_screen_is_supported_where_the_backend_installed_a_setter() {
        reset();
        runtime_shared::host::install_fullscreen_setter(None);
        assert!(!is_supported(Capability::Fullscreen));
        runtime_shared::host::install_fullscreen_setter(Some(Rc::new(|_| {})));
        assert!(is_supported(Capability::Fullscreen));
        runtime_shared::host::install_fullscreen_setter(None);
    }
}
