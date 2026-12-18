# `window`

The app's **main window**, changed while the app runs: its title, the
document it shows, its size limits, whether it resizes, its level, and
minimise / maximise / restore.

```rust
// In a component: while it is mounted, the title follows the signal.
window::use_title(rx!(format!("{} — Notes", doc.get().name)));
window::use_edited(rx!(doc.get().dirty));

// From anywhere on the UI thread.
window::set_represented_file(Some(path.clone()));
window::set_size_limits(Some(window::Size::new(640.0, 480.0)), None);
window::set_always_on_top(true);

// Whether this run does it at all.
if window::is_supported(window::Capability::AlwaysOnTop) { /* … */ }
```

## What you get

- `set_title(title)` / `use_title(title)`: the title bar (the tab's title on
  the web). `use_title` takes a `String`, a signal, a memo or an `rx!`, and
  holds while its component is mounted. The last mounted one shows; when it
  unmounts the one before it does, and with none the `set_title` value.
- `set_edited(bool)` / `use_edited(edited)`: the document has unsaved changes
  (macOS draws a dot in the close button). Stacks like the title.
- `set_represented_file(Option<PathBuf>)`: the file the window shows. macOS
  puts its icon in the title bar (drag it to move the file) and ⌘-click
  shows its path.
- `set_size_limits(min, max)`: the content's smallest and largest size, in
  logical pixels (without the title bar or frame); `None` lifts a limit. A
  window already outside them is resized into them.
- `set_resizable(bool)`, `set_always_on_top(bool)`, `set_fullscreen(bool)`.
- `minimize()`, `maximize()`, `restore()` (back from minimised, else from
  maximised).
- `is_supported(Capability)`: whether this run does it. Before the host has
  made its window, and on a host without one, it answers `false`.

## Frames and drag regions

```rust
window::set_frame(window::Frame::HiddenTitleBar);

#[component]
fn Header() -> Element {
    let insets = window::system_button_insets();
    ui! {
        DragRegion(style = move || header_rules(insets.get())) {
            text { "Notes" }
            Button(label = "Share", on_click = share)   // keeps its own press
        }
    }
}
```

- `set_frame(Frame)`: `Standard`; `HiddenTitleBar` (the content runs to the
  top edge, the system buttons stay over it); `Frameless` (no title bar and
  no system buttons; the edges still resize).
- `system_button_insets()`: a `ReadSignal<Insets>` of the space the system
  buttons take over the content (on macOS the traffic lights' corner: the
  title bar's height at the top, the buttons' width plus their margin at the
  left). Zero where nothing sits over the content. It follows `set_frame`.
- `DragRegion { … }`: pressing in it and dragging moves the window. Controls
  inside it keep their own presses. Where there is no window to move it is a
  plain view.
  Its `style` takes what a `view`'s does: rules (`Some(rules)` too), a
  stylesheet entry, or a closure over signals and style tokens, which
  follows them (a theme swap included): `DragRegion(style = Bar())`.

| | macOS (AppKit and GPU) | Windows (Win32 and GPU) | Linux (GTK) |
|---|---|---|---|
| Hidden title bar | ✅ | — (not yet: needs a run on Windows) | ◐ a slim header bar with only the window controls; content stays below it |
| Frameless | ✅ still rounded, shadowed and focusable | ✅ | ✅ |
| Drag region | ✅ | ✅ | ✅ |
| Drag region double-click | ✅ zoom or minimise, by the system setting | ✅ maximise / restore | ✅ by `gtk-titlebar-double-click` |
| System-button insets | ✅ | zero | zero |

On Linux, a header bar the `toolbar` SDK put up is left alone by the hidden
title bar.

A double-click in a drag region does what a double-click on the system's
title bar does. On macOS that's the reader's setting (System Settings ›
Desktop & Dock: zoom, minimise or nothing; macOS 15's "fill" zooms, the
nearest public call). On Windows it maximises or restores, and on GTK it
follows `gtk-titlebar-double-click`.

## A custom window bar

```rust
// Hidden title bar: a coloured 52 px header, the traffic lights centred in it.
window::set_frame(window::Frame::HiddenTitleBar);
window::set_system_button_placement(Some(window::SystemButtonPlacement::centered_in(52.0)));

// Frameless: the header's own close / minimise / maximise.
#[component]
fn Controls() -> Element {
    let maximized = window::is_maximized();
    let active = window::is_active();
    let minimize: Rc<dyn Fn()> = Rc::new(window::minimize);
    let restore: Rc<dyn Fn()> = Rc::new(window::restore);
    let maximize: Rc<dyn Fn()> = Rc::new(window::maximize);
    let close: Rc<dyn Fn()> = Rc::new(window::close);
    ui! {
        DragRegion {
            view(style = move || dimmed(active.get())) {   // fade while inactive
                IconButton(icon = Some(icons_lucide::MINUS), label = Some("Minimise".into()), on_click = minimize)
                if maximized.get() {
                    IconButton(icon = Some(icons_lucide::COPY), label = Some("Restore".into()), on_click = restore.clone())
                } else {
                    IconButton(icon = Some(icons_lucide::SQUARE), label = Some("Maximise".into()), on_click = maximize.clone())
                }
                IconButton(icon = Some(icons_lucide::X), label = Some("Close".into()), on_click = close)
            }
        }
    }
}

// Standard frame, tinted to a style token: the token resolves inside the
// `rx!`, so a theme swap re-tints the bar.
window::use_title_bar_color(rx!(Some(idea_ui::tokens().intent.primary.soft_bg().resolve())));
```

- `close()`: closes the window as its close button does, through the
  system's should-close path (on the GPU host, its close request; on
  Windows, `WM_CLOSE`; on GTK, `close-request`), with every frame.
- `is_maximized()`, `is_fullscreen()`, `is_active()`: `ReadSignal<bool>`s
  that follow the system, for a maximise button that shows "restore" and a
  bar that dims while the window is inactive. Where the window can't be
  followed they rest at not maximised, not full screen, and active.
- `set_system_button_placement(Some(SystemButtonPlacement::centered_in(h).leading(x)))`:
  the traffic lights centred in a bar `h` tall, optionally `x` from the
  leading edge, while the frame is the hidden title bar. AppKit lays the
  title bar out again on resizes, on leaving full screen and on appearance
  changes; the placement is put back each time. `system_button_insets()`
  reports the moved buttons, and reads zero in full screen, where the
  buttons are in the bar the system slides down. `None` gives them back
  their place.
- `set_title_bar_color(Some(color))` / `use_title_bar_color(color)`: tint
  the standard title bar, keeping its title, buttons, drag and double-click.
  The title and buttons turn light or dark to read on it. `use_` follows a
  signal or an `rx!`: resolve a style token there and the bar follows a
  theme swap. It stacks like the title. It shows with the standard frame
  only: the other frames have no system bar to tint.

| | macOS (AppKit and GPU) | Windows (Win32 and GPU) | Linux (GTK) |
|---|---|---|---|
| Close | ✅ `performClose:` | ✅ `WM_CLOSE` | ✅ `close-request` |
| Maximised, full screen, active | ✅ zoomed, full screen, key or main | ✅ `IsZoomed`, a frameless window covering its monitor, `WM_ACTIVATE` | ✅ `maximized`, `fullscreened`, `is-active` |
| System-button placement | ✅ | — (no system button over the content) | — |
| Title-bar colour | ✅ a tint view in the title bar; dark or light title | ✅ Windows 11 `DWMWA_CAPTION_COLOR` and `DWMWA_TEXT_COLOR`; Windows 10 answers unsupported | — |

The Windows hidden title bar is still pending a run on Windows, so a
Windows app's custom bar uses `Frame::Frameless` for now. On macOS the tint
is a view of its own in the title bar, not the window's background colour,
which the AppKit host keeps for the app's background.

The example `examples/window-bars` (in this crate) shows the three bars:
`cargo run -p window-bars --features appkit` (or `gpu`).

## Backdrop

```rust
window::set_backdrop(window::Backdrop::Material);   // or Blur, or None
```

The material shows wherever the app's content is transparent, so give the
app (or the parts that should show it) a transparent background. On macOS it
is an `NSVisualEffectView` under the content (the window-background material
for `Material`, the HUD material for `Blur`), on the AppKit host and the GPU
host (which then draws its surface see-through). Windows (Mica, Acrylic) and
GTK answer unsupported: the Win32 host paints its client area opaque, and the
change that lets DWM's backdrop through has not been run on Windows.

## Where it works

| | macOS (AppKit and GPU) | Windows (Win32 and GPU) | Linux (GTK) | web |
|---|---|---|---|---|
| Title | ✅ | ✅ | ✅ | `document.title` |
| Represented file, edited dot | ✅ | — | — | — |
| Minimum size | ✅ | ✅ | ✅ | — |
| Maximum size | ✅ | ✅ | — | — |
| Resizable | ✅ | ✅ | ✅ | — |
| Always on top | ✅ | ✅ | — | — |
| Full screen | ✅ | ✅ | ✅ | ✅ |
| Minimise / maximise / restore | ✅ | ✅ | ✅ | — |
| Close | ✅ | ✅ | ✅ | — |
| Maximised / full screen / active signals | ✅ | ✅ | ✅ | — |
| System-button placement | ✅ | — | — | — |
| Title-bar colour | ✅ | ✅ Windows 11 | — | — |

Phones, the terminal and ESP have no window to change: every call does
nothing there. On the GPU host's simulator skins the skin owns the window's
size, so size limits and resizable are refused while one is up. The GPU host
on Linux records no window, so it gets nothing yet.

## Tests

- `cargo test -p window`: the stacking, the state signals, the placement's
  insets, the double-click and contrast decisions, and the calls the
  platform gets, through a recording leg, with components mounted on
  host-mock; and `macos_window`, which makes a real (never shown) `NSWindow`
  and reads every setter back from AppKit: close through a refusing
  delegate, the zoom signal from the resize notification, the traffic
  lights placed through a resize and an appearance change, the tint view,
  and a synthetic double-click in a mounted `DragRegion`.
- `gtk_window` reads the GTK window back; run it under `xvfb-run` (Docker on
  the Mac).

Design: `docs/proposals/desktop-chrome-sdk.md`.
