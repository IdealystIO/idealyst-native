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
        DragRegion(style = Some(header_rules(insets.get()))) {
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

| | macOS (AppKit and GPU) | Windows (Win32 and GPU) | Linux (GTK) |
|---|---|---|---|
| Hidden title bar | ✅ | — (not yet: needs a run on Windows) | ◐ a slim header bar with only the window controls; content stays below it |
| Frameless | ✅ still rounded, shadowed and focusable | ✅ | ✅ |
| Drag region | ✅ | ✅ | ✅ |
| System-button insets | ✅ | zero | zero |

On Linux, a header bar the `toolbar` SDK put up is left alone by the hidden
title bar.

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

Phones, the terminal and ESP have no window to change: every call does
nothing there. On the GPU host's simulator skins the skin owns the window's
size, so size limits and resizable are refused while one is up. The GPU host
on Linux records no window, so it gets nothing yet.

## Tests

- `cargo test -p window`: the stacking and the calls the platform gets,
  through a recording leg, with components mounted on host-mock; and
  `macos_window`, which makes a real (never shown) `NSWindow` and reads every
  setter back from AppKit.
- `gtk_window` reads the GTK window back; run it under `xvfb-run` (Docker on
  the Mac).

Design: `docs/proposals/desktop-chrome-sdk.md`.
