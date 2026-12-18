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
//! | Close | ✅ | ✅ | ✅ | — |
//! | Maximised / full screen / active signals | ✅ | ✅ | ✅ | — |
//! | System-button placement | ✅ | — | — | — |
//! | Title-bar colour | ✅ | ✅ Windows 11 | — | — |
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
//!     DragRegion(style = move || header_rules(insets.get())) {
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
//! | Drag region double-click | ✅ zoom or minimise, by the system setting | ✅ maximise / restore | ✅ by `gtk-titlebar-double-click` |
//! | System-button insets | ✅ | zero | zero |
//!
//! ## A custom window bar
//!
//! A bar of the app's own colour, content and controls, on either frame:
//!
//! ```ignore
//! // Hidden title bar: the traffic lights stay, centred in a 52 px header.
//! window::set_frame(window::Frame::HiddenTitleBar);
//! window::set_system_button_placement(Some(window::SystemButtonPlacement::centered_in(52.0)));
//!
//! // Frameless: the bar draws its own buttons, driven by the window's state.
//! let maximized = window::is_maximized();
//! let active = window::is_active();
//! ui! {
//!     DragRegion(style = move || bar(active.get())) {
//!         text { "Notes" }
//!         Button(label = "–", on_click = window::minimize)
//!         Button(label = rx!(if maximized.get() { "Restore" } else { "Maximise" }),
//!                on_click = move || if maximized.get() { window::restore() } else { window::maximize() })
//!         Button(label = "×", on_click = window::close)
//!     }
//! }
//! ```
//!
//! - [`close`] closes the window through the system's should-close path,
//!   as its close button does.
//! - [`is_maximized`], [`is_fullscreen`] and [`is_active`] are read signals
//!   that follow the system: swap the maximise icon, dim the bar while the
//!   window is inactive.
//! - [`set_system_button_placement`] centres the traffic lights in a bar
//!   taller than the system's, and keeps them there through resizes, full
//!   screen and appearance changes; [`system_button_insets`] reports them
//!   where they are.
//! - [`set_title_bar_color`] / [`use_title_bar_color`] tint the standard
//!   title bar without hiding it; the `use_` form follows a style token or
//!   the colour scheme.
//!
//! | | macOS (AppKit and GPU) | Windows (Win32 and GPU) | Linux (GTK) |
//! |---|---|---|---|
//! | Close | ✅ `performClose:` | ✅ `WM_CLOSE` | ✅ `close-request` |
//! | Maximised, full screen, active | ✅ | ✅ | ✅ |
//! | System-button placement | ✅ | — | — |
//! | Title-bar colour | ✅ | ✅ Windows 11 (`DWMWA_CAPTION_COLOR`) | — |
//!
//! The Windows hidden title bar is still pending a run on Windows, so a
//! Windows app's custom bar uses [`Frame::Frameless`] for now.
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

use policy::{Limits, Stack, WindowState};
use runtime_shared::Color;
use runtime_vocabulary::style_attach::{IntoStyleProp, StyleProp};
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
    /// [`close`].
    Close,
    /// [`is_maximized`], [`is_fullscreen`] and [`is_active`] follow the
    /// window. Without it they keep their resting values.
    State,
    /// [`set_system_button_placement`] moves the system buttons.
    SystemButtonPlacement,
    /// [`set_title_bar_color`] / [`use_title_bar_color`] tint the standard
    /// title bar.
    TitleBarColor,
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

/// Where the system buttons sit in a [`Frame::HiddenTitleBar`] window's top
/// bar, for a custom header taller than the system's title bar (see
/// [`set_system_button_placement`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SystemButtonPlacement {
    /// The height of the bar the buttons are centred in, from the window's
    /// top edge, in logical px: the custom header's height.
    pub bar_height: f32,
    /// From the window's leading edge to the first button, in logical px.
    /// `None` keeps the system's margin.
    pub leading: Option<f32>,
}

impl SystemButtonPlacement {
    /// The buttons centred in a bar `bar_height` logical px tall, at the
    /// system's margin from the leading edge.
    pub const fn centered_in(bar_height: f32) -> Self {
        Self { bar_height, leading: None }
    }

    /// The first button `leading` logical px from the window's leading edge.
    pub const fn leading(mut self, leading: f32) -> Self {
        self.leading = Some(leading);
        self
    }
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
    title_bar_color: Stack<Option<Color>>,
    placement: Option<SystemButtonPlacement>,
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
            title_bar_color: Stack::with_base(None),
            placement: None,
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
    TitleBarColor(Option<Color>),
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
        if let Some(c) = s.title_bar_color.take_call() {
            calls.push(Call::TitleBarColor(c));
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
                Call::TitleBarColor(c) => backend::set_title_bar_color(c.as_ref().and_then(parse_color)),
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

/// Close the window as its close button does: through the system's
/// should-close path, so whatever answers the close button answers this too
/// (on the GPU host, its close request; on Windows, `WM_CLOSE`; on GTK,
/// `close-request`). Closing the main window quits the app on every desktop
/// host. Works with every frame, the frameless one included, so a custom
/// bar's close button calls it.
pub fn close() {
    if !renders_on_a_server() {
        backend::close();
    }
}

/// Whether the window is maximised (macOS: zoomed), following the system:
/// what a custom bar's maximise button reads to show "maximise" or
/// "restore". `false` where the window can't be followed
/// ([`Capability::State`]).
///
/// Call it in a component body or an effect.
pub fn is_maximized() -> ReadSignal<bool> {
    chrome_ctx().maximized.read_only()
}

/// Whether the window is in full screen, following the system (the green
/// button, the menu, [`set_fullscreen`], the reader's own shortcut). `false`
/// where the window can't be followed ([`Capability::State`]).
///
/// Call it in a component body or an effect.
pub fn is_fullscreen() -> ReadSignal<bool> {
    chrome_ctx().fullscreen.read_only()
}

/// Whether the window is the one the reader is working in (macOS: the key
/// or main window; Windows: the active window; GTK: `is-active`), following
/// the system: what a custom bar dims by, as the system dims its own title
/// bar. `true` where the window can't be followed ([`Capability::State`]),
/// so a bar is never drawn dimmed for want of a window to ask.
///
/// Call it in a component body or an effect.
pub fn is_active() -> ReadSignal<bool> {
    chrome_ctx().active.read_only()
}

/// Place the system buttons in a [`Frame::HiddenTitleBar`] window's top bar,
/// for a custom header taller than the system's title bar: centred in a bar
/// `bar_height` tall, optionally at a leading margin of the app's. `None`
/// gives them back their system place. The placement holds through resizes,
/// full screen and appearance changes, applies whenever the frame is the
/// hidden title bar (it can be set before [`set_frame`]), and
/// [`system_button_insets`] reports the buttons where they now are.
/// macOS only ([`Capability::SystemButtonPlacement`]).
pub fn set_system_button_placement(placement: Option<SystemButtonPlacement>) {
    let changed = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let changed = s.placement != placement;
        s.placement = placement;
        changed
    });
    if changed && !renders_on_a_server() {
        report_insets(backend::set_system_button_placement(placement));
    }
}

/// Tint the standard title bar `color`, keeping it (its title, its buttons,
/// its drag and double-click), or give it back its system colour with
/// `None`. The title and the buttons switch to light or dark to read on the
/// tint. A mounted [`use_title_bar_color`] shows over it until it unmounts.
/// It shows with [`Frame::Standard`]; the other frames have no system bar to
/// tint, and the app's own header draws its colour. A colour that doesn't
/// parse (`#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb()`, `rgba()`) clears the tint,
/// with a warning.
pub fn set_title_bar_color(color: Option<Color>) {
    update(|s| s.title_bar_color.set(color));
}

/// Tint the standard title bar while the calling component's scope is alive,
/// following `color`: an `Option<Color>`, a signal, a memo or an `rx!`.
/// Resolve the app's style token inside an `rx!` and the bar follows a theme
/// swap; pick by the colour scheme there and it follows dark mode. Stacks
/// like the title. See [`set_title_bar_color`].
///
/// Call it in a component body, like an effect.
pub fn use_title_bar_color(color: impl Into<Reactive<Option<Color>>>) {
    let color = color.into();
    let hold: RefCell<Option<Hold>> = RefCell::new(None);
    effect!({
        let color = color.get();
        let mut hold = hold.borrow_mut();
        match hold.as_ref() {
            Some(h) => update(|s| s.title_bar_color.update(h.id, color)),
            None => {
                let id = update(|s| s.title_bar_color.hold(color));
                *hold = Some(Hold { id, release: |s, id| s.title_bar_color.release(id) });
            }
        }
    });
}

/// A title-bar colour, parsed; `None`, with a warning, when it doesn't parse.
fn parse_color(color: &Color) -> Option<runtime_shared::color::Rgba> {
    match runtime_shared::color::parse(&color.0) {
        Ok(rgba) => Some(rgba),
        Err(_) => {
            runtime_shared::logging::log(
                runtime_shared::logging::LogLevel::Warn,
                &format!("window::set_title_bar_color: {:?} is not a colour; the bar keeps its system colour", color.0),
            );
            None
        }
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
    report_insets(backend::set_frame(frame));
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
    /// What the platform last reported: what a world's signals start from.
    static REPORTED: Cell<Reported> = const { Cell::new(Reported {
        insets: Insets { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0 },
        state: WindowState { maximized: false, fullscreen: false, active: true },
    }) };
    /// The last world's chrome signals, for a report from outside a world
    /// (a window notification, an event handler).
    static LAST_CTX: Cell<Option<ChromeCtx>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
struct Reported {
    insets: Insets,
    state: WindowState,
}

/// One world's window signals, `provide`d at its root.
#[derive(Clone, Copy)]
struct ChromeCtx {
    insets: Signal<Insets>,
    maximized: Signal<bool>,
    fullscreen: Signal<bool>,
    active: Signal<bool>,
}

/// The ambient world's window signals, made on first use. Making them starts
/// following the window, once per window.
fn chrome_ctx() -> ChromeCtx {
    if let Some(ctx) = inject::<ChromeCtx>() {
        LAST_CTX.with(|l| l.set(Some(ctx)));
        return ctx;
    }
    if !renders_on_a_server() {
        if let Some(state) = backend::watch() {
            REPORTED.with(|r| r.set(Reported { state, ..r.get() }));
        }
    }
    let Reported { insets, state } = REPORTED.with(Cell::get);
    // World-root owned: the first reader may be a transient subtree.
    let ctx = unscope(|| ChromeCtx {
        insets: signal(insets),
        maximized: signal(state.maximized),
        fullscreen: signal(state.fullscreen),
        active: signal(state.active),
    });
    unscope(|| provide(ctx));
    LAST_CTX.with(|l| l.set(Some(ctx)));
    ctx
}

/// The signals to write: the ambient world's, else the last ones made. A
/// write on a world that is gone does nothing.
fn chrome_ctx_if_any() -> Option<ChromeCtx> {
    if runtime_core::world_is_entered() {
        return inject::<ChromeCtx>().or_else(|| LAST_CTX.with(Cell::get));
    }
    LAST_CTX.with(Cell::get)
}

/// The platform reports where the system buttons now sit over the content.
/// From a native callback too: a change asks the backend for a flush.
pub(crate) fn report_insets(insets: Insets) {
    let changed = REPORTED.with(|r| {
        let was = r.get();
        r.set(Reported { insets, ..was });
        was.insets != insets
    });
    if changed {
        if let Some(ctx) = chrome_ctx_if_any() {
            ctx.insets.set(insets);
        }
        runtime_shared::host::request_flush();
    }
}

/// The platform reports the window's state. From a native callback too: a
/// change asks the backend for a flush. The web and the unsupported targets
/// have no window state to report.
#[cfg_attr(not(any(test, target_os = "macos", target_os = "windows", target_os = "linux")), allow(dead_code))]
pub(crate) fn report_state(state: WindowState) {
    let changed = REPORTED.with(|r| {
        let was = r.get();
        r.set(Reported { state, ..was });
        was.state != state
    });
    if changed {
        if let Some(ctx) = chrome_ctx_if_any() {
            ctx.maximized.set(state.maximized);
            ctx.fullscreen.set(state.fullscreen);
            ctx.active.set(state.active);
        }
        runtime_shared::host::request_flush();
    }
}

/// Where the system window buttons sit over the content, as the space to
/// keep clear at each edge, in logical px: what a [`Frame::HiddenTitleBar`]
/// header pads by (on macOS, the traffic lights at the top left, where
/// [`set_system_button_placement`] put them). Zero where no system button
/// sits over the content (a standard frame, a frameless window, full screen,
/// Windows, Linux). Follows [`set_frame`], the placement and full screen.
///
/// Call it in a component body or an effect.
pub fn system_button_insets() -> ReadSignal<Insets> {
    chrome_ctx().insets.read_only()
}

/// What a [`DragRegion`]'s `style` takes: whatever a `view`'s style takes.
/// Resolved rules (`Some(rules)` too), a stylesheet application or a bare
/// sheet, or a closure returning either. A closure (`move || ..`) is
/// reactive: it re-applies when the signals it reads change, theme-token
/// styles following a theme change.
///
/// Build one with `.into()`, which is what a `DragRegion(style = ..)` call
/// does.
#[derive(Default)]
pub struct RegionStyle(Option<StyleProp>);

/// Anything a view's style takes, `Some(rules)` and `None` included.
impl<T: IntoStyleProp> From<T> for RegionStyle {
    fn from(style: T) -> Self {
        RegionStyle(Some(style.into_style_prop()))
    }
}

/// [`DragRegion`]'s props.
#[runtime_core::props]
#[derive(Default)]
pub struct DragRegionProps {
    /// The region's own style (its size, padding, background) with the same
    /// forms a plain view's style takes: rules, a stylesheet entry, or a
    /// closure over signals and style tokens. A plain view's by default.
    #[prop(static)]
    pub style: RegionStyle,
    /// What the region holds. Controls among them keep their presses.
    pub children: Vec<Element>,
}

/// A region that moves the window when the reader presses in it and drags:
/// the header of a [`Frame::HiddenTitleBar`] or [`Frame::Frameless`] window.
/// A control inside it (a button, a field) takes its own press as usual.
/// Where there is no window to move, it is a plain view.
///
/// ```ignore
/// DragRegion(style = Header::default()) {   // a stylesheet entry
///     text { "Notes" }
///     Button(label = "Share", on_click = share)
/// }
///
/// DragRegion(style = move || dimmed(active.get())) { .. }   // reactive
/// ```
#[component(children)]
pub fn DragRegion(props: DragRegionProps) -> Element {
    let DragRegionProps { style, children } = props;
    let style = style.0.unwrap_or_else(|| StyleRules::default().into_style_prop());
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
        view(style = style) {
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
        REPORTED.with(|r| r.set(Reported { insets: Insets::default(), state: WindowState::default() }));
        LAST_CTX.with(|l| l.set(None));
        backend::reset();
    }

    #[runtime_core::component]
    fn Tinted(color: Signal<Option<Color>>) -> Element {
        use_title_bar_color(color);
        ui! { view {} }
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

    /// A bar's own theme: one token, so a swap has something to re-resolve.
    #[derive(runtime_core::Tokens, Clone)]
    #[tokens(default = bar_light)]
    struct BarTheme {
        surface: Color,
    }

    fn bar_light() -> BarTheme {
        BarTheme { surface: "#ffffff".into() }
    }

    fn bar_dark() -> BarTheme {
        BarTheme { surface: "#111827".into() }
    }

    runtime_core::stylesheet! {
        /// A region style written in theme tokens, as an app's bar is.
        pub TokenBar<BarTheme> {
            base(t) {
                background: t.surface(),
            }
        }
    }

    /// Mounts `region` under a harness that records each applied background,
    /// and returns the harness, the realized tree and the region's node.
    fn mount_region(region: impl FnOnce() -> Element + 'static) -> (Harness, Box<dyn std::any::Any>, host_mock::Node) {
        reset();
        host_mock::pump::install_scheduler();
        let h = Harness::new();
        h.set_style_line(|node, rules| {
            let bg = rules.background.as_ref().map(|b| b.resolve().0).unwrap_or_default();
            format!("apply_style n{node} background={bg}")
        });
        let tree = h.world.enter(region);
        let realized = h.mount(tree);
        h.flush();
        let node = h.shared.touch_handlers.borrow()[0].0;
        (h, Box::new(realized), node)
    }

    fn applied(h: &Harness, node: host_mock::Node) -> Option<String> {
        let prefix = format!("apply_style n{node} ");
        h.take_log().into_iter().rev().find(|l| l.starts_with(&prefix))
    }

    /// `DragRegion(style = ..)` took only `Option<StyleRules>`, so a
    /// stylesheet entry or a token style could not reach the region. A
    /// stylesheet entry now lands on the region's view and re-resolves
    /// when the theme is swapped.
    #[test]
    fn a_drag_region_takes_a_token_stylesheet_and_follows_a_theme_swap() {
        use runtime_core::Tokens;
        let (h, _realized, region) = mount_region(|| {
            BarTheme::install(bar_light());
            ui! { DragRegion(style = TokenBar()) { text { "Notes" } } }
        });
        assert_eq!(applied(&h, region).as_deref(), Some(format!("apply_style n{region} background=#ffffff").as_str()));
        h.world.enter(|| BarTheme::set(bar_dark()));
        h.world.flush();
        assert_eq!(applied(&h, region).as_deref(), Some(format!("apply_style n{region} background=#111827").as_str()));
    }

    /// A closure style is reactive on the region: a signal it reads, and a
    /// token it resolves, both re-apply it.
    #[test]
    fn a_drag_region_closure_style_follows_its_signals() {
        let dim = Rc::new(Cell::new(None::<Signal<bool>>));
        let (h, _realized, region) = mount_region({
            let dim = dim.clone();
            move || {
                let sig = signal(false);
                dim.set(Some(sig));
                let style = move || StyleRules {
                    background: Some(Color(if sig.get() { "#000000" } else { "#ffffff" }.into()).into()),
                    ..StyleRules::default()
                };
                ui! { DragRegion(style = style) { text { "Notes" } } }
            }
        });
        assert_eq!(applied(&h, region).as_deref(), Some(format!("apply_style n{region} background=#ffffff").as_str()));
        let sig = dim.get().expect("built");
        h.world.enter(|| sig.set(true));
        h.world.flush();
        assert_eq!(applied(&h, region).as_deref(), Some(format!("apply_style n{region} background=#000000").as_str()));
    }

    /// The prop's former type, `Option<StyleRules>`, still compiles and
    /// still reaches the view.
    #[test]
    fn a_drag_region_still_takes_some_rules() {
        let (h, _realized, region) = mount_region(|| {
            let rules = StyleRules { background: Some(Color("#abcdef".into()).into()), ..StyleRules::default() };
            ui! { DragRegion(style = Some(rules)) { text { "Notes" } } }
        });
        assert_eq!(applied(&h, region).as_deref(), Some(format!("apply_style n{region} background=#abcdef").as_str()));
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

    #[test]
    fn close_reaches_the_platform_and_a_server_render_closes_nothing() {
        reset();
        close();
        assert_eq!(backend::told(), vec![Told::Close]);
        backend::reset();
        runtime_shared::backend::install_current_platform(runtime_shared::host::Platform::Web);
        close();
        assert!(backend::told().is_empty());
    }

    /// The three state signals start from what the window is in, follow
    /// what the system reports from outside the world (a notification), and
    /// a world made later starts from the last report.
    #[test]
    fn the_state_signals_follow_what_the_system_reports() {
        reset();
        host_mock::pump::install_scheduler();
        let h = Harness::new();
        let (maximized, fullscreen, active) = h.world.enter(|| (is_maximized(), is_fullscreen(), is_active()));
        let read = || h.world.enter(|| (maximized.get(), fullscreen.get(), active.get()));
        assert_eq!(read(), (false, false, true), "no window to follow: active, not maximised");
        backend::system_reports(WindowState { maximized: true, fullscreen: false, active: true });
        h.flush();
        assert_eq!(read(), (true, false, true), "zoomed");
        backend::system_reports(WindowState { maximized: true, fullscreen: false, active: false });
        h.flush();
        assert_eq!(read(), (true, false, false), "another window took the keys");
        backend::system_reports(WindowState { maximized: false, fullscreen: true, active: true });
        h.flush();
        assert_eq!(read(), (false, true, true), "full screen");
        let later = Harness::new();
        assert_eq!(later.world.enter(|| (is_maximized().get(), is_fullscreen().get())), (false, true));
    }

    /// The first state signal a world makes finds the window as it is.
    #[test]
    fn the_state_signals_start_from_the_window_as_it_is() {
        reset();
        host_mock::pump::install_scheduler();
        backend::system_reports(WindowState { maximized: true, fullscreen: false, active: false });
        REPORTED.with(|r| r.set(Reported { insets: Insets::default(), state: WindowState::default() }));
        let h = Harness::new();
        assert_eq!(h.world.enter(|| (is_maximized().get(), is_active().get())), (true, false));
    }

    /// A placement set before the frame waits for the hidden title bar; the
    /// insets report the moved buttons, nothing in full screen, and the
    /// system's place once the placement is lifted.
    #[test]
    fn a_placement_moves_the_insets_with_the_hidden_title_bar_and_not_in_full_screen() {
        reset();
        host_mock::pump::install_scheduler();
        let h = Harness::new();
        let insets = h.world.enter(system_button_insets);
        let read = || h.world.enter(|| insets.get());
        let placement = SystemButtonPlacement::centered_in(52.0).leading(20.0);
        set_system_button_placement(Some(placement));
        set_system_button_placement(Some(placement));
        h.flush();
        assert_eq!(read(), Insets::default(), "a standard frame has nothing over the content");
        set_frame(Frame::HiddenTitleBar);
        h.flush();
        assert_eq!(read(), Insets { top: 52.0, left: 20.0 + 62.0 + 8.0, ..Insets::default() });
        backend::system_reports(WindowState { maximized: false, fullscreen: true, active: true });
        h.flush();
        assert_eq!(read(), Insets::default(), "full screen: the buttons are in the system's bar");
        backend::system_reports(WindowState::default());
        h.flush();
        assert_eq!(read().top, 52.0, "back out of full screen");
        set_system_button_placement(None);
        h.flush();
        assert_eq!(read(), backend::HIDDEN_TITLE_BAR_INSETS);
        assert_eq!(
            backend::told(),
            vec![Told::Placement(Some(placement)), Told::Frame(Frame::HiddenTitleBar), Told::Placement(None)]
        );
    }

    /// The tint reaches the platform once per change, parsed; a mounted one
    /// shows over the set one and gives way when it unmounts; a colour that
    /// doesn't parse clears the tint.
    #[test]
    fn title_bar_colours_stack_and_their_scope_owns_them() {
        use runtime_shared::color::Rgba;
        reset();
        host_mock::pump::install_scheduler();
        let dark = Rgba { r: 0x1e, g: 0x1e, b: 0x2e, a: 0xff };
        let blue = Rgba { r: 0x3b, g: 0x5b, b: 0xdb, a: 0xff };
        set_title_bar_color(Some(Color("#1e1e2e".into())));
        set_title_bar_color(Some(Color("#1e1e2e".into())));
        assert_eq!(backend::told(), vec![Told::TitleBarColor(Some(dark))]);
        let h = Harness::new();
        type Out = (Signal<bool>, Signal<Option<Color>>);
        let out: Rc<Cell<Option<Out>>> = Rc::default();
        let tree = {
            let out = out.clone();
            h.world.enter(move || {
                let (shown, color) = (signal(true), signal(Some(Color("#3b5bdb".into()))));
                out.set(Some((shown, color)));
                ui! {
                    view {
                        if shown.get() {
                            Tinted(color = color)
                        }
                    }
                }
            })
        };
        let _realized = h.mount(tree);
        h.flush();
        let (shown, color) = out.get().expect("built");
        assert_eq!(backend::told().last(), Some(&Told::TitleBarColor(Some(blue))), "the mounted tint shows");
        h.world.enter(|| color.set(None));
        h.flush();
        assert_eq!(backend::told().last(), Some(&Told::TitleBarColor(None)), "it follows its signal");
        h.world.enter(|| shown.set(false));
        h.flush();
        assert_eq!(backend::told().last(), Some(&Told::TitleBarColor(Some(dark))), "the set tint once it unmounts");
        set_title_bar_color(Some(Color("not a colour".into())));
        assert_eq!(backend::told().last(), Some(&Told::TitleBarColor(None)));
    }
}
