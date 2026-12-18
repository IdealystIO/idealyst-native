# Proposal: desktop chrome SDKs

> **Status:** proposal, 2026-12-10 (LumiTask #2813).
> Nicho answered every open question on 2026-12-10, each as recommended.
> Phases 1 and 2 are built. Phase 1: the `app-icon` crate (badge and
> runtime icon on macOS, Windows, web, and the iOS count) and the
> main-window seam, installed by the AppKit, Win32 and GTK hosts. Phase 2:
> host-winit records its window too; `menu` (16.0.0, `install` takes only
> the spec) and `toolbar` (16.0.0) find the window through the seam and
> flush their clicks through `runtime_shared::host::request_flush`, so both
> work on the GPU host; Windows, GTK and the GPU host have fullscreen
> setters. Phase 3: the `window` crate (title, edited dot, represented
> file, size limits, resizable, always on top, minimise/maximise/restore)
> on macOS, Windows, GTK and the web title; the Win32 host shows its
> window after the app mounts. Phase 4: frames, drag regions and the
> system-button insets (macOS hidden title bar and frameless on any host,
> Windows frameless, GTK both); the Windows hidden title bar waits for a
> run on Windows (see the item's comments for the three choices made).
> Phase 5: `app-icon` progress and attention on macOS and Windows, and the
> Linux LauncherEntry count and progress; `app_icon::Capability` is now
> non-exhaustive (a major bump). Phase 6: `window::set_backdrop` on macOS
> (AppKit and GPU hosts; the GPU host gained a see-through surface through
> `runtime_shared::host::set_window_transparent`); Windows Mica/Acrylic wait
> for a run on Windows, since the Win32 host paints its client area opaque.
> Phase 7 (tray) is not built: only when asked for. Phase 8, custom
> window bars (Nicho, 2026-12-18, for apps like Lumicode): `window::close`
> (the should-close path), the `is_maximized` / `is_fullscreen` /
> `is_active` read signals, traffic-light placement for a taller hidden
> title bar (macOS), a double-click in a drag region (zoom or minimise by
> the macOS setting, maximise on Windows, `gtk-titlebar-double-click` on
> GTK), and a tinted standard title bar (macOS; Windows 11 caption colour).
> Placement and tint are no-ops on GTK; Windows placement waits for the
> hidden title bar.

Nicho, 2026-12-10: "I want desktop controls for things like menu bars, app
icon updates, window frame styles, badges and such, and other things that
web (and sometimes native) don't support. Ideally as an SDK, backends that
don't support the feature nothing happens."

This document says what each control maps to on each platform, how an SDK
reaches the app and the window on every desktop host (the GPU host
included, which `menu` and `toolbar` can't reach today), the author API,
and the order to build it in.

Sources read: `crates/sdk/client/{menu,toolbar,keep-awake,notifications}`,
`crates/gpu-backend/host/appkit/src/{boot,app,app_delegate}.rs` (the native
AppKit host, despite its path), `crates/host/win32/src/{lib,app}.rs`,
`crates/host/gtk/src/lib.rs`, `crates/gpu-backend/host/winit/src/app.rs`,
`crates/gpu-backend/api/src/{profile,native_view}.rs`,
`crates/gpu-backend/engine/src/{host,app_pointer,newcore,backend_impl}.rs`,
`crates/backend/{macos,windows,linux,web}`, `crates/runtime/shared/src/{host,page_meta}.rs`,
`crates/runtime/vocabulary/src/{caps/app,backend}.rs`.

## Where things stand

- **One window per app, held nowhere.** Every host makes its window as a
  local inside `run_with` and never stores it. Code reaches it only through
  the backend: macOS `MacosBackend::host_root()` and its `window`, Windows
  `WindowsBackend::host_hwnd()`, GTK `LinuxBackend::host_window()`. On the
  GPU host (host-winit) the window is a private field (`App.window`) and
  nothing outside the host can reach it. There is no multi-window API and
  no framework `WindowId`.
- **The window is made with fixed options.** Each host's `RunOptions` is
  `{title, width, height}`; the style (`Titled|Closable|Resizable|Miniaturizable`
  on AppKit, `WS_OVERLAPPEDWINDOW` on Win32) is hard-coded.
- **Chrome controls that exist:** `runtime_shared::host::set_fullscreen`
  (macOS and web install a setter; Windows, GTK and the GPU host don't),
  `AppEnvOps::set_app_background` (window background colour on macOS), the
  `menu` SDK, the `toolbar` SDK. Nothing anywhere sets a title after boot,
  a size limit, a style mask, an icon, a badge, dock progress, attention,
  window level or represented file. No backend implements
  `set_page_metadata` except SSR and email, and nothing reads
  `take_page_metadata`, so `PageMetadata.title` does nothing on a running
  app.
- **Why `menu` and `toolbar` are no-ops on the GPU host.** `menu::install`
  takes `&mut MacosBackend` (or `WindowsBackend`, `LinuxBackend`), which a
  GPU app never has: `backend_macos::with_global_backend` finds nothing and
  runs nothing. `toolbar::register` downcasts the registry to
  `Registry<MacosBackend>` and friends; host-winit's is
  `Registry<WgpuBackend>`, so it falls to the placeholder. The macOS menu
  only uses the backend for its `MainThreadMarker`; the bar itself goes on
  the global `NSApp`.
- **SDKs that already work on every macOS host** (`share`, `file-picker`,
  `file-export`) don't take a backend at all: they ask `NSApp` for its
  `keyWindow` / `mainWindow`. That is the shape to copy.
- **`Platform` can't name Windows or Linux** (`Custom("windows")`,
  `Custom("linux")`). The SDK must not need it to: support is a question of
  the capability, not the platform.

## Capability matrix

✅ native call, ◐ partial (says how), — no-op (`is_supported` is `false`).
"GPU" is host-winit, the only GPU app host for desktop today (macOS, via
`idealyst dev --macos --gpu`); host-macos-desktop, host-windows-desktop and
host-linux-desktop are embed hosts that own no window and get the
process-level column of their parent app. Linux is GTK4.

### App level (one per process)

| Capability | macOS (AppKit and GPU) | Windows | Linux GTK4 | Web | iOS | Android |
|---|---|---|---|---|---|---|
| Runtime app icon | ✅ `NSApp.applicationIconImage` (dock; `nil` restores the bundle icon; not kept after quit) | ✅ `WM_SETICON` `ICON_BIG`/`ICON_SMALL` from `CreateIconIndirect` (taskbar and title bar) | — GTK4 dropped `gtk_window_set_icon`; icons come from the theme by name and Wayland reads the `.desktop` file | ✅ swap the `<link rel="icon">` href to a blob URL | — (`setAlternateIconName` picks only a bundled icon, with a system alert: a different capability) | — (activity-alias swap: same) |
| Badge: count | ✅ `NSApp.dockTile.badgeLabel = "3"` | ✅ `ITaskbarList3::SetOverlayIcon` with a drawn overlay (see question 2) | ◐ `com.canonical.Unity.LauncherEntry` `count` over D-Bus: KDE, Plank, Dash-to-Dock; stock GNOME shows nothing | ✅ `navigator.setAppBadge(n)`, installed PWAs (Chromium, Safari 17+) | ✅ `UNUserNotificationCenter.setBadgeCount` (iOS 16+; needs badge permission from `notifications`) | — launchers derive badges from notifications |
| Badge: dot | ◐ no dock dot; a one-space `badgeLabel` shows an empty badge (question 3) | ✅ overlay | — (LauncherEntry has counts only) | ✅ `navigator.setAppBadge()` | — | — |
| Icon progress | ✅ `NSDockTile.contentView` with an app-icon view and an `NSProgressIndicator`, then `display` | ✅ `ITaskbarList3::SetProgressValue` / `SetProgressState` | ◐ LauncherEntry `progress` + `progress-visible` (same docks as count) | — | — | — |
| Request attention | ✅ `NSApp.requestUserAttention` (informational: one bounce; critical: until active) | ✅ `FlashWindowEx` (`FLASHW_TRAY`, count 1, or `FLASHW_TIMERNOFG`) | — GTK4 has no urgency hint (X11-only through gdk-x11; Wayland needs an xdg-activation token the app doesn't have) | — | — | — |
| Tray / status item | ✅ `NSStatusBar.systemStatusBar` `statusItemWithLength:` | ✅ `Shell_NotifyIconW` | ◐ StatusNotifierItem over D-Bus (KDE, GNOME with the AppIndicator extension) | — | — | — |

### Window level

| Capability | macOS AppKit | GPU (winit on macOS) | Windows | Linux GTK4 | Web | iOS | Android |
|---|---|---|---|---|---|---|---|
| Title | ✅ `NSWindow.title` | ✅ `Window::set_title` | ✅ `SetWindowTextW` | ✅ `gtk_window_set_title` | ✅ `document.title` | ◐ `UIScene.title` (iPad app switcher) | ◐ `setTaskDescription` label (Recents) |
| Represented file | ✅ `representedURL` (proxy icon, ⌘-click path menu) | ✅ same, through the `NSWindow` | — | — | — | — | — |
| Edited dot | ✅ `setDocumentEdited` | ✅ same | — (a `*` in the title is a convention, not an API: the app can do it with `set_title`) | — | — | — | — |
| Min / max content size | ✅ `contentMinSize` / `contentMaxSize` | ✅ `set_min_inner_size` / `set_max_inner_size` (skins hold the delegate: see below) | ✅ `WM_GETMINMAXINFO` (host change: the host's `wnd_proc` answers it today) | ◐ min only (`set_size_request`); GTK4 has no maximum | — | — | — |
| Resizable | ✅ style mask `Resizable` | ✅ `set_resizable` | ✅ `WS_THICKFRAME` + `SWP_FRAMECHANGED` | ✅ `set_resizable` | — | — | — |
| Always on top | ✅ `NSWindow.level = .floating` | ✅ `set_window_level` | ✅ `SetWindowPos(HWND_TOPMOST)` | — GTK4 dropped `set_keep_above` | — | — | — |
| Fullscreen | ✅ exists (`set_fullscreen`) | ✅ `set_fullscreen(Borderless)` (setter missing today) | ✅ style swap to `WS_POPUP` over the monitor rect (setter missing today) | ✅ `fullscreen()` (setter missing today) | ✅ exists (Fullscreen API) | — | — |
| Minimise / maximise / restore | ✅ `miniaturize:` / `zoom:` / `deminiaturize:` | ✅ `set_minimized` / `set_maximized` | ✅ `ShowWindow(SW_MINIMIZE / SW_MAXIMIZE / SW_RESTORE)` | ✅ `minimize` / `maximize` / `unmaximize` | — | — | — |
| Frame: hidden title bar (content runs under it, system buttons kept) | ✅ `FullSizeContentView` + `titlebarAppearsTransparent` + `titleVisibility = .hidden` | ✅ same, through the `NSWindow` | ◐ `WM_NCCALCSIZE` removes the caption; `DwmExtendFrameIntoClientArea` keeps the caption buttons on Windows 11 only | ◐ `set_titlebar` with an empty `GtkHeaderBar` that shows only the window controls | — | — | — |
| Frame: frameless (no frame, no system buttons) | ✅ style mask `Borderless` (+ `Resizable` to keep edges) | ✅ `set_decorations(false)` | ✅ `WS_POPUP \| WS_THICKFRAME` | ✅ `set_decorated(false)` | — | — | — |
| Drag region (frameless/hidden) | ✅ `performWindowDragWithEvent:` | ✅ `Window::drag_window` | ✅ `WM_NCHITTEST` → `HTCAPTION` | ✅ `GtkWindowHandle` / `begin_move` | — | — | — |
| System-button insets (where the traffic lights or caption buttons sit) | ✅ `standardWindowButton:` frames | ✅ same | ✅ `DWMWA_CAPTION_BUTTON_BOUNDS` | ◐ header bar allocation | — | — | — |
| Backdrop: material (wallpaper-tinted) | ✅ `NSVisualEffectView` `.windowBackground` | ◐ needs a transparent surface and the view behind the `CAMetalLayer` | ✅ `DWMWA_SYSTEMBACKDROP_TYPE` Mica (Windows 11 22H2+) | — | — | — | — |
| Backdrop: blur (see-through) | ✅ `NSVisualEffectView` `.hudWindow`, `.behindWindow` | ◐ same as above | ✅ Acrylic (`DWMSBT_TRANSIENTWINDOW`) | — | — | — | — |
| Traffic-light position (built: `set_system_button_placement`) | ✅ size the title bar's container and centre the `standardWindowButton:` views in it, again after each title-bar layout | ✅ same | — (waits for the hidden title bar) | — | — | — | — |
| Close (built: `close`) | ✅ `performClose:` | ✅ same (winit's close request) | ✅ `WM_CLOSE` | ✅ `gtk_window_close` | — | — | — |
| Maximised / full screen / active signals (built) | ✅ window notifications: `isZoomed`, the full-screen style bit, key or main | ✅ same | ✅ chained procedure: `IsZoomed`, a frameless window covering its monitor, `WM_ACTIVATE` | ✅ `maximized`, `fullscreened`, `is-active` notifies | — | — | — |
| Title-bar colour (built: `set_title_bar_color`) | ✅ a tint view under the title bar's title and buttons, transparent title bar, dark or light appearance | ✅ same | ✅ Windows 11 `DWMWA_CAPTION_COLOR` / `DWMWA_TEXT_COLOR` | — (CSD-only CSS, not run on Linux) | — | — | — |
| Corner style | — (titled windows are always rounded) | — | ✅ `DWMWA_WINDOW_CORNER_PREFERENCE` | — | — | — | — |

Two rows show the uniform-behaviour rule (§7) at work:

- **Badge text.** macOS takes any short string; nothing else can show one.
  The badge is a count or a dot, nothing more, so a "3" means the same
  wherever it shows.
- **Progress states.** Windows also has paused, error and indeterminate;
  macOS and Linux have only a fraction. Progress is `Option<f32>`.

macOS-only rows (represented file, edited dot, traffic-light position) are
fine under Nicho's rule: a no-op elsewhere, with `is_supported` saying so.
Corner style is Windows-only and is left out (question 6).

## Crate layout

Three crates, split by what each must reach:

| Crate | Holds | Reaches |
|---|---|---|
| `app-icon` | runtime icon, badge, progress, attention | the process: `NSApp`, the session bus, `navigator`, `UNUserNotificationCenter`. Windows needs the main `HWND` (taskbar calls are per window). |
| `window` | title, represented file, edited dot, size limits, resizable, always on top, minimise/maximise, frame, drag regions, system-button insets, backdrop | the window object, through the new seam below. |
| `tray` (later) | status / tray item | the process; reuses `menu`'s `Menu` / `MenuItem` types for its menu. |

Why not one crate: the app-level half builds and ships with no window seam
at all (macOS and web need nothing from the host), so it can land first and
alone; the window half needs a framework change. Why not one crate per
control: they share the seam, the `is_supported` table, the test harness and
one `cfg` tree, and a crate per setter would be ten copies of that. Why
`tray` apart: it brings a menu and click events, overlaps `menu` and pulls
D-Bus on Linux; nobody has asked for it yet. The names carry no `idealyst-` prefix,
like every SDK crate: `app-icon`, `window`, `tray`.

Each crate is the keep-awake shape: one crate, `cfg`-gated
`#[path = "macos.rs"] mod backend;` legs, an `unsupported.rs` leg for every
other target, and a `policy.rs` with no platform call in it, unit-tested on
host-mock.

### The seam: one window handle, installed by every host

The window crate needs the window on every desktop host. Today it would
need `with_global_backend` on macOS, `newcore::with_backend` on Windows and
Linux, and nothing on GPU. Instead:

```rust
// runtime-shared, backend-author surface, next to install_fullscreen_setter.
pub enum NativeWindow {
    /// An `NSWindow *`. AppKit host and host-winit on macOS.
    AppKit(NonNull<c_void>),
    /// An `HWND`. Win32 host and host-winit on Windows.
    Win32(isize),
    /// A `GtkWindow *`. GTK host.
    Gtk(NonNull<c_void>),
}

pub fn install_main_window(window: Option<NativeWindow>);
pub fn main_window() -> Option<NativeWindow>;
```

- **Raw pointers, not typed objects.** runtime-shared takes no objc2,
  `windows` or gtk4 dependency, and the SDK doesn't have to match the
  host's crate versions to downcast. The SDK leg wraps the pointer itself
  (`Retained::retain`, `HWND(p)`, `from_glib_none`). Lifetime: the host
  installs it when the window exists and clears it before the window is
  released; the window outlives the app tree on every host.
- **Hosts install it:** AppKit `boot.rs` after `NSWindow` init; Win32 after
  `create_host_window`; GTK in `connect_activate`; host-winit in `resumed`
  from its `raw_window_handle` (it already pulls the `NSView` there for
  `native_view::set_native_parent`). Four small host changes and one enum.
- **`menu` and `toolbar` move to it.** `menu::install` stops taking the
  backend: macOS needs only a `MainThreadMarker` and `NSApp`, Windows the
  `HWND` from `main_window()`, GTK the window. `toolbar`'s mount handler
  stays a registry payload but reads `main_window()` instead of
  downcasting the registry, so it registers for any `Registry<H>`. That
  gives both SDKs the GPU host. It is a breaking change to `menu::install`'s
  signature (major bump); see question 1.
- **Why not more caps on `AppEnvOps`.** `fullscreen_setter` is the
  precedent, but one closure per control in the vocabulary is the core
  growing a widget-sized surface (§3), and each backend would carry the
  same native calls twice (once for AppKit, once for winit-on-macOS). One
  handle in, native calls in the SDK.
- **Why not `raw-window-handle`.** It has no GTK variant (GTK4 hides the
  surface behind GDK), and the SDK needs the toolkit object, not the
  surface.
- **The fullscreen setter** stays where it is. The window crate's
  `set_fullscreen` is a re-export of `runtime_shared::host::set_fullscreen`,
  and phase 2 adds the missing setters for Windows, GTK and the GPU host.

### Things the GPU host must not lose

- host-winit replaces the `NSWindow` delegate with `AspectLock` for
  simulator skins (fixed-size device frames), and that delegate's
  `windowWillClose` exits the process. The window crate never sets a
  delegate: everything it does is a property or a method on the window.
  Size limits on a skin are refused (`is_supported` false while a skin is
  up), since the skin owns the size.
- The frame row needs the engine to draw under the title bar and report
  where the system buttons are; that is the insets signal below, which the
  layout reads like `safe_area`.

## Author API

Small, unopinionated, a setter per control, and a `use_` form where a
signal is the natural source (the keep-awake pattern). Every call is a
no-op where unsupported. No call takes a platform, and nothing needs one.

### `app-icon`

```rust
pub enum Badge { Count(u32), Dot }

pub fn set_badge(badge: Option<Badge>);
pub fn use_badge(badge: impl Into<Reactive<Option<Badge>>>); // clears when the scope ends

pub fn set_progress(fraction: Option<f32>);                  // 0.0..=1.0, None hides
pub fn use_progress(fraction: impl Into<Reactive<Option<f32>>>);

pub struct Icon { /* width, height, rgba */ }               // Icon::from_rgba(w, h, rgba)
pub fn set_icon(icon: Option<Icon>);                         // None restores the built icon

pub enum Attention { Once, UntilFocused }
pub fn request_attention(kind: Attention);                   // a no-op while the app is focused

pub enum Capability { Icon, Badge, BadgeDot, Progress, Attention }
pub fn is_supported(capability: Capability) -> bool;
```

- **`Count(0)` clears the badge**, as `None` does. iOS and web clear on
  zero already; macOS would show a "0", so the macOS leg sends `nil`.
- **`is_supported` answers for this run**, not for the platform: web
  answers `Badge` only when `navigator.setAppBadge` exists, Linux asks the
  session bus once whether a LauncherEntry consumer is there, iOS answers
  `true` and the call does nothing until the `notifications` SDK has badge
  permission (asking is that SDK's job, not this one's).
- **Words.** Windows needs an accessible description for the overlay
  ("3 unread"): it comes from `app_icon_labels()`, English until the app
  installs its own, and the count text is a `Fn(u32) -> String` ([idealyst-components](../../.claude/skills/idealyst-components/SKILL.md) §9.6b).
  Nothing else in the crate shows words.
- **Not here:** badge text, progress states, dock menus, a dock tile drawn
  by the app (that is a `graphics` surface in the tile, and nobody has
  asked).

### `window`

```rust
pub fn set_title(title: impl Into<String>);
pub fn use_title(title: impl Into<Reactive<String>>);
pub fn set_represented_file(path: Option<PathBuf>);
pub fn set_edited(edited: bool);
pub fn use_edited(edited: impl Into<Reactive<bool>>);

pub fn set_size_limits(min: Option<Size>, max: Option<Size>); // content size, logical px
pub fn set_resizable(on: bool);
pub fn set_always_on_top(on: bool);
pub fn set_fullscreen(on: bool);                               // = runtime_shared::host::set_fullscreen
pub fn minimize();
pub fn maximize();
pub fn restore();

pub enum Frame { Standard, HiddenTitleBar, Frameless }
pub fn set_frame(frame: Frame);
pub enum Backdrop { None, Material, Blur }
pub fn set_backdrop(backdrop: Backdrop);

/// Where the system window buttons sit, in content coordinates: the
/// space a HiddenTitleBar layout keeps clear. Zero where there are none.
pub fn system_button_insets() -> ReadSignal<Insets>;

/// A registry payload: the region it covers drags the window.
#[component] pub fn DragRegion(children: Vec<Element>) -> Element;

pub enum Capability { Title, RepresentedFile, Edited, SizeLimits, MaxSize, Resizable,
                      AlwaysOnTop, Fullscreen, MinimizeMaximize, Frame(Frame),
                      Backdrop(Backdrop), DragRegion, Close, State,
                      SystemButtonPlacement, TitleBarColor }
pub fn is_supported(capability: Capability) -> bool;

// Phase 8: custom window bars.
pub fn close();                                    // the should-close path
pub fn is_maximized() -> ReadSignal<bool>;         // follow the system
pub fn is_fullscreen() -> ReadSignal<bool>;
pub fn is_active() -> ReadSignal<bool>;
pub struct SystemButtonPlacement { pub bar_height: f32, pub leading: Option<f32> }
pub fn set_system_button_placement(placement: Option<SystemButtonPlacement>);
pub fn set_title_bar_color(color: Option<Color>);
pub fn use_title_bar_color(color: impl Into<Reactive<Option<Color>>>);
```

- **The state signals rest where nothing can be followed** at not
  maximised, not full screen, and *active*, so a custom bar is never drawn
  dimmed for want of a window to ask.
- **The placement applies only with the hidden title bar**, and the tint
  only with the standard frame: the other frames have no system bar to
  place buttons in or to tint. Each can be set before the frame and waits
  for it.
- **The tint is not the window's background colour** on macOS: the AppKit
  host paints the app's background there on every theme change, so the
  tint is a view of its own at the bottom of the title bar.
- **The insets read zero in full screen**: the buttons are then in the bar
  the system slides down over the app, not over the content.

- **`DragRegion` is the only in-tree piece**, so it is the only scene
  `Registry` payload; it mounts a plain view on every backend and adds the
  drag behaviour on the four desktop ones. Everything else is a direct
  call, the `menu` shape.
- **`system_button_insets` is a read signal**, not a layout policy: the
  app decides what to do with the space (a toolbar beside the traffic
  lights, a padded header). On a standard frame it reads zero.
- **`use_title` and `PageMetadata.title`.** Today nothing reads
  `PageMetadata` on a running app. Two choices: the web and native
  backends implement `set_page_metadata` and `use_title` writes through
  it, or `PageMetadata` stays a server-render concept and `window` owns the
  live title. This proposal takes the second (question 5): a live window
  title is chrome, and an SSR page's `<title>` is a document head.
- **Frame and backdrop are calls, not boot options.** Every toolkit can
  change them after the window exists (style mask, `SetWindowLongPtr` +
  `SWP_FRAMECHANGED`, `set_decorated`). AppKit and GTK mount the app
  before they show the window, so a frame set in the root component never
  flashes. Win32 shows the window first (`app.rs:234`, then
  `newcore::start` at `:244`); phase 3 moves `ShowWindow` after the mount.
- **Backdrop needs a clear background.** With a backdrop the window's
  background must be transparent where the app wants the material to show;
  the app does that with its own styles (`set_app_background` to
  transparent). The SDK doesn't change the app's colours.

## Web

What a page can honestly do, and nothing it would have to fake:

- **Title:** `document.title` (`Document::set_title` is already bound in
  `runtime/web-glue/src/dom_api.rs` and unused).
- **Icon:** point every `<link rel="icon">` at a PNG data URL drawn from
  the `Icon`'s pixels in a canvas; `None` restores the href the build
  wrote (`tools/build/web` emits it).
- **Badge:** `navigator.setAppBadge(n)` / `setAppBadge()` / `clearAppBadge()`.
  It shows only for an installed PWA (Chromium on desktop and Android
  installs, Safari 17+ web apps); `is_supported(Badge)` checks that the
  method exists, not that the app is installed, because a page can't
  tell reliably. A browser tab gets nothing.
- **Fullscreen:** already there.
- **No-op:** progress, attention, represented file, edited, size limits,
  frame, backdrop, minimise/maximise, always on top, drag regions. A
  favicon dot or a title that blinks are app choices the author can build
  from `set_icon` and `set_title`; the SDK doesn't fake attention.

## Multi-window

Every host is single-window today, and the framework has no `WindowId`.
The API above targets **the main window** and **the app**, and says so in
its names (`main_window()` in the seam).

When multi-window arrives it brings a framework `WindowId` (from whatever
opens a window, not from this SDK), and the window crate grows a handle:

```rust
pub fn window(id: WindowId) -> Window;   // later
impl Window { pub fn set_title(&self, …); … }
```

with the free functions kept as the main window's. The app-icon crate
doesn't change: icon, badge, progress and attention are per app on macOS,
Linux and web, and on Windows the SDK applies them to the main window's
taskbar button. The seam becomes `install_window(WindowId, NativeWindow)`.
Designing more now would be guessing at the multi-window API.

## Testing

Per [AGENTS.md](../../AGENTS.md) §1 and §8, every capability lands with tests:

- **Policy tests on host-mock (every capability).** Each crate's
  `policy.rs` decides what the platform is told: `use_badge` sets and
  clears with its scope, two `use_badge`s in one app (last mounted wins,
  and the earlier one returns when it unmounts), `Count(0)` versus `None`,
  progress clamping, `request_attention` swallowed while the app is
  focused, `use_title` following its signal. The backend leg is a
  recording fake in tests, like keep-awake's `engaged()`.
- **Seam tests.** `install_main_window` / `main_window` in runtime-shared;
  each host installs it before the app mounts (a host test where one
  exists: host-winit and AppKit have boot tests).
- **Native read-back tests (per platform, one run each).** The window
  half can read its own work back: `NSWindow.title`, `styleMask`,
  `contentMinSize`, `level`, `dockTile.badgeLabel`; `GetWindowTextW`,
  `GetWindowLongPtrW`, `DwmGetWindowAttribute`; `gtk_window_get_title`,
  `is_decorated`; `document.title`, the icon link's href. These open a
  real window, so they follow the AppKit test rule (one run, ask before
  repeating) and Windows waits for the VM hold to lift (cross-compile
  check only until then).
- **Real-window checks (eyes, then a Robot screenshot):** the frame styles
  and drag regions (that dragging moves the window and the system buttons
  still work), the backdrop, dock progress drawing, the Windows overlay
  icon, Linux LauncherEntry on KDE. No read-back proves a pixel.
- **Robot.** `app_state` grows nothing; a later `window_state` Robot read
  (title, frame, badge) is worth it only if E2E suites want to assert on
  chrome. Not in this proposal.

## Phases

1. **app-icon on macOS, Windows, GPU and web: badge and runtime icon.**
   - macOS: `NSApp` calls, on any macOS host (AppKit or winit), no seam
     needed.
   - Windows: needs the `HWND`, so this phase lands the seam
     (`NativeWindow`, `install_main_window`) in runtime-shared and the four
     hosts.
   - Web: `setAppBadge`, favicon swap.
   - iOS badge count rides along (one call) if question 4 says yes.
   - Proof: policy tests, the seam test, read-back of `badgeLabel` /
     `applicationIconImage` on macOS, favicon href and a stubbed
     `navigator.setAppBadge` on web, cross-compile on Windows.
2. **`menu` and `toolbar` on the seam.** The GPU host gets both; the
   GPU-host fullscreen, Windows and GTK fullscreen setters land too.
3. **window: title, edited, represented file, size limits, resizable,
   always on top, minimise/maximise.** Win32 shows after mount.
4. **window: frame, drag regions, system-button insets.** Needs the GPU
   engine to draw under the title bar.
5. **app-icon: progress and attention; Linux LauncherEntry for badge and
   progress.**
6. **window: backdrop.** Needs a transparent GPU surface on macOS.
7. **tray**, only when asked for.

## Open questions for Nicho

1. **Answered: yes.** **Break `menu::install`'s signature to reach the GPU host?** Dropping
   the backend argument is a major bump of `menu` (and a one-line change
   in each app's root). *Recommendation: yes, in phase 2.* Keeping the old
   signature means keeping the per-backend downcasts the seam replaces.
2. **Answered: draw a default.** **Windows count badge.** Win32 apps show a badge only as a 16×16
   overlay icon, so a count means the SDK draws one: a disk and a number,
   in the system font. Draw a default, or require the author to pass the
   overlay image? *Recommendation: draw a default (a red disk with
   white digits, like the dock's), and add a `set_badge_image` override.* The
   alternative leaves `Badge::Count` a no-op on Windows.
3. **Answered: use it.** **Dot badge on macOS.** The dock has no dot; the closest is a one-space
   `badgeLabel`, which shows a small empty red badge. Use it, or make
   `BadgeDot` unsupported on macOS? *Recommendation: use it; it reads as a
   dot.*
4. **Answered: include iOS.** **Phones in `app-icon`.** iOS can set the icon badge count; Android
   can't without a notification. Include the iOS count (badge permission
   comes from `notifications`), or keep the crate desktop and web only?
   *Recommendation: include it; `is_supported` covers Android.*
5. **Answered: `window` owns it.** **Live title: `window::use_title`, or `PageMetadata.title` on every
   backend?** *Recommendation: `window` owns the live title;
   `PageMetadata` stays the server-render head.* The other way puts window
   chrome in the core vocabulary.
6. **Answered: leave both out; traffic-light position built later (phase 8,
   Nicho asked for it on 2026-12-18).** **Windows-only and macOS-only extras:** corner style (Windows),
   traffic-light position (macOS). Include them as one-platform
   capabilities, or leave them out until asked? *Recommendation: leave
   both out;* the hidden title bar plus insets covers the common need.
7. **Answered: RGBA only.** **Icon input type.** `Icon { width, height, rgba }` keeps the crate free
   of image decoders. Accept the framework's `ImageSource` too (decoding
   on the SDK side)? *Recommendation: RGBA only for now;* an app that has a
   PNG decodes it with the crate it already uses.
