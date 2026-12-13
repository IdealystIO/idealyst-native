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
//! ## Frames and drag regions
//!
//! [`set_frame`] trades the standard title bar for [`Frame::HiddenTitleBar`]
//! (the content runs under the title bar, the system buttons stay) or
//! [`Frame::Frameless`] (no title bar, no system buttons). The app then draws
//! its own header, keeps [`system_button_insets`] clear, and makes it drag
//! the window with [`DragRegion`]:
//!
//! ```ignore
//! window::set_frame(window::Frame::HiddenTitleBar);
//! let insets = window::system_button_insets();
//! ui! {
//!     DragRegion(style = Some(header_rules(insets))) {
//!         text { "Notes" }
//!     }
//! }
//! ```
//!
//! | | macOS (AppKit and GPU) | Windows (Win32 and GPU) | Linux (GTK) |
//! |---|---|---|---|
//! | Hidden title bar | ✅ content under it, the traffic lights kept | — | ◐ a slim header bar with only the window controls; content stays below it |
//! | Frameless | ✅ the traffic lights hidden too; still rounded, shadowed and focusable | ✅ | ✅ |
//! | Drag region | ✅ | ✅ | ✅ |
//! | System-button insets | ✅ | zero | zero |
//!
//! ## Backdrop
//!
//! [`set_backdrop`] shows a material or a blur behind the app where its
//! content is transparent: `NSVisualEffectView` behind the content on macOS
//! (the AppKit host), Mica and Acrylic on Windows 11 22H2 and later. GTK has
//! none.
//!
//! Call on the UI thread. Design: `docs/proposals/desktop-chrome-sdk.md`.

#![deny(missing_docs)]

mod policy;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use policy::{Limits, Stack};
use runtime_core::{
    component, effect, inject, provide, signal, ui, unscope, Element, ReadSignal, Reactive, Signal, StyleRules,
    TouchEvent, TouchPhase, TouchResponse,
};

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
    /// [`set_frame`] with this frame.
    Frame(Frame),
    /// [`DragRegion`] moves the window.
    DragRegion,
    /// [`set_backdrop`] with this backdrop.
    Backdrop(Backdrop),
}

/// What the window shows behind the app's content, where the content is
/// transparent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Backdrop {
    /// The window's own background. The default.
    #[default]
    None,
    /// A material tinted by the desktop behind the window (macOS window
    /// background material, Windows 11 Mica).
    Material,
    /// A see-through blur of what is behind the window (macOS HUD material,
    /// Windows 11 Acrylic).
    Blur,
}

/// The window's frame: what of the system's title bar and buttons it shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Frame {
    /// The system's title bar and buttons. The default.
    #[default]
    Standard,
    /// No title bar; the content runs to the window's top edge and the
    /// system buttons stay where they were, over it. Keep
    /// [`system_button_insets`] clear, and give the reader a [`DragRegion`].
    HiddenTitleBar,
    /// No title bar and no system buttons: the app draws all of its chrome,
    /// a [`DragRegion`] included. The window keeps its edges for resizing.
    Frameless,
}

/// Space at each edge of the content, in logical px.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    /// From the top edge.
    pub top: f32,
    /// From the right edge.
    pub right: f32,
    /// From the bottom edge.
    pub bottom: f32,
    /// From the left edge.
    pub left: f32,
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
    frame: Frame,
    backdrop: Backdrop,
    title: Stack<String>,
    edited: Stack<bool>,
    represented: Option<PathBuf>,
    limits: Limits,
}

impl Default for State {
    fn default() -> Self {
        Self {
            frame: Frame::Standard,
            backdrop: Backdrop::None,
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

/// Show the window with `frame`. On a platform without that frame this does
/// nothing (see [`Capability::Frame`]). [`system_button_insets`] follows.
pub fn set_frame(frame: Frame) {
    let changed = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let changed = s.frame != frame;
        s.frame = frame;
        changed
    });
    if !changed || renders_on_a_server() {
        return;
    }
    let insets = backend::set_frame(frame);
    INSETS.with(|i| i.set(insets));
    if let Some(ctx) = insets_ctx_if_any() {
        ctx.set(insets);
    }
}

/// Show `backdrop` behind the app's content. It shows only where the content
/// is transparent: give the app a transparent background where the material
/// should show (`set_app_background`, or the root's own style). On a platform
/// without that backdrop this does nothing (see [`Capability::Backdrop`]).
pub fn set_backdrop(backdrop: Backdrop) {
    let changed = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let changed = s.backdrop != backdrop;
        s.backdrop = backdrop;
        changed
    });
    if changed && !renders_on_a_server() {
        backend::set_backdrop(backdrop);
    }
}

runtime_tls::thread_local! {
    /// The insets the platform last reported: what a world's signal starts
    /// from.
    static INSETS: Cell<Insets> = const { Cell::new(Insets { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0 }) };
    /// The last world's insets signal, for a frame set from outside a world.
    static LAST_INSETS: Cell<Option<Signal<Insets>>> = const { Cell::new(None) };
}

/// One world's insets signal, `provide`d at its root.
#[derive(Clone, Copy)]
struct InsetsCtx(Signal<Insets>);

/// The ambient world's insets signal, made on first use.
fn insets_ctx() -> Signal<Insets> {
    if let Some(InsetsCtx(s)) = inject::<InsetsCtx>() {
        LAST_INSETS.with(|l| l.set(Some(s)));
        return s;
    }
    // World-root owned: the first reader may be a transient subtree.
    let s = unscope(|| signal(INSETS.with(Cell::get)));
    unscope(|| provide(InsetsCtx(s)));
    LAST_INSETS.with(|l| l.set(Some(s)));
    s
}

/// The insets signal to write: the ambient world's, else the last one made.
/// A write on a world that is gone does nothing.
fn insets_ctx_if_any() -> Option<Signal<Insets>> {
    if runtime_core::world_is_entered() {
        return inject::<InsetsCtx>().map(|InsetsCtx(s)| s).or_else(|| LAST_INSETS.with(Cell::get));
    }
    LAST_INSETS.with(Cell::get)
}

/// Where the system window buttons sit over the content, as the space to
/// keep clear at each edge, in logical px: what a [`Frame::HiddenTitleBar`]
/// header pads by (on macOS, the traffic lights at the top left). Zero where
/// no system button sits over the content (a standard frame, a frameless
/// window, Windows, Linux). Follows [`set_frame`].
///
/// Call it in a component body or an effect.
pub fn system_button_insets() -> ReadSignal<Insets> {
    insets_ctx().read_only()
}

/// [`DragRegion`]'s props.
#[runtime_core::props]
#[derive(Default)]
pub struct DragRegionProps {
    /// The region's own style (its size, padding, background); a plain
    /// view's by default.
    #[prop(static)]
    pub style: Option<StyleRules>,
    /// What the region holds. Controls among them keep their presses.
    pub children: Vec<Element>,
}

/// A region that moves the window when the reader presses in it and drags:
/// the header of a [`Frame::HiddenTitleBar`] or [`Frame::Frameless`] window.
/// A control inside it (a button, a field) takes its own press as usual.
/// Where there is no window to move, it is a plain view.
///
/// ```ignore
/// DragRegion(style = Some(header)) {
///     text { "Notes" }
///     Button(label = "Share", on_click = share)
/// }
/// ```
#[component(children)]
pub fn DragRegion(props: DragRegionProps) -> Element {
    let DragRegionProps { style, children } = props;
    let rules = style.unwrap_or_default();
    let touch = move |ev: &TouchEvent| -> TouchResponse {
        match ev.phase {
            // The platform runs its own drag from here until the button
            // goes up, and the up never reaches the app: the next press
            // replaces this route.
            TouchPhase::Began if !renders_on_a_server() && backend::begin_drag(ev.window_position.x, ev.window_position.y) => {
                TouchResponse::CLAIMED
            }
            _ => TouchResponse::IGNORED,
        }
    };
    ui! {
        view(style = move || rules.clone()) {
            children
        }.on_touch(touch)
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

    /// The frame reaches the platform once per change, and the insets
    /// signal a component read follows it, even when the frame is set from
    /// outside the world (an event handler).
    #[test]
    fn set_frame_tells_the_platform_and_the_insets_follow() {
        reset();
        host_mock::pump::install_scheduler();
        let h = Harness::new();
        let insets = h.world.enter(system_button_insets);
        assert_eq!(h.world.enter(|| insets.get()), Insets::default());
        set_frame(Frame::HiddenTitleBar);
        set_frame(Frame::HiddenTitleBar);
        h.flush();
        assert_eq!(h.world.enter(|| insets.get()), backend::HIDDEN_TITLE_BAR_INSETS);
        set_frame(Frame::Frameless);
        h.flush();
        assert_eq!(h.world.enter(|| insets.get()), Insets::default(), "no buttons over a frameless window");
        assert_eq!(backend::told(), vec![Told::Frame(Frame::HiddenTitleBar), Told::Frame(Frame::Frameless)]);
        // A world made later starts from what the platform last reported.
        set_frame(Frame::HiddenTitleBar);
        let later = Harness::new();
        assert_eq!(later.world.enter(|| system_button_insets().get()), backend::HIDDEN_TITLE_BAR_INSETS);
    }

    /// A press in a drag region, or on plain content inside it, starts the
    /// window drag at the press; a control inside it keeps its own press.
    #[test]
    fn a_drag_region_drags_the_window_and_its_controls_keep_their_presses() {
        use runtime_core::{IntoElement, TouchPhase, TouchPoint};
        reset();
        host_mock::pump::install_scheduler();
        let h = Harness::new();
        let pressed = Rc::new(Cell::new(false));
        let tree = {
            let pressed = pressed.clone();
            h.world.enter(move || {
                let control = runtime_core::pressable(vec![ui! { text { "Share" } }], move || pressed.set(true))
                    .into_element();
                ui! {
                    DragRegion {
                        text { "Notes" }
                        control
                    }
                }
            })
        };
        let _realized = h.mount(tree);
        h.flush();
        let region = h.shared.touch_handlers.borrow()[0].0;
        h.touch(region, TouchPhase::Began, TouchPoint::new(40.0, 12.0), 0);
        assert_eq!(backend::told(), vec![Told::Drag(40.0, 12.0)]);
        let text = h.children_of(region)[0];
        h.touch(text, TouchPhase::Began, TouchPoint::new(5.0, 6.0), 100);
        assert_eq!(backend::told().last(), Some(&Told::Drag(5.0, 6.0)), "plain content drags too");
        let control = *h.shared.press_by_node.borrow().keys().next().expect("the control");
        h.touch(control, TouchPhase::Began, TouchPoint::new(90.0, 10.0), 200);
        assert_eq!(backend::told().len(), 2, "the control's press is its own");
    }

    #[test]
    fn set_backdrop_tells_the_platform_once_per_change() {
        reset();
        set_backdrop(Backdrop::Material);
        set_backdrop(Backdrop::Material);
        set_backdrop(Backdrop::None);
        assert_eq!(backend::told(), vec![Told::Backdrop(Backdrop::Material), Told::Backdrop(Backdrop::None)]);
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
