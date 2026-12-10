# `toolbar`

A `Toolbar` primitive for desktop window chrome, built on the
framework's scene-registry extension mechanism. On **macOS** it attaches
an `NSToolbar` to the main window's title bar, on **Windows** a
Common-Controls toolbar docked at the top of the client area, on **GTK4**
a `GtkHeaderBar`. It finds the window through
`runtime_shared::host::main_window`, which the native desktop hosts and
the GPU host (`host-winit`) all record, so it works on either. With no
main window (phones, web, terminal) it renders an empty view and nothing
else.

This follows the project's mobile-first philosophy: toolbar / menu chrome
belongs in third-party SDKs, not the host capability set.

```rust
// App bootstrap: pass `register` to the boot entry's registry seam.
host_appkit::newcore::run_with(
    || app(),
    host_appkit::newcore::RunOptions::default(),
    |registry| toolbar::register(registry),
)?;

// Inside a `ui!` block. Mount it first in the root column: on Windows the
// toolbar covers the top of the client area and its in-tree view takes its
// height, pushing the content below; elsewhere the view is empty. Near the
// root, the items closure is also owned by a long-lived scope.
let count = signal(0_i32);
ui! {
    view {
        { toolbar::Toolbar(toolbar::ToolbarProps {
            items: Box::new(move || vec![
                toolbar::ToolbarItem::button("Save")
                    .icon("square.and.arrow.down")
                    .on_click({ let c = count.clone(); move || c.set(c.get() + 1) })
                    .into(),
                toolbar::ToolbarItem::flexible_space(),
                toolbar::ToolbarItem::button("Reload")
                    .on_click(|| log::info!("reload"))
                    .into(),
            ]),
            ..Default::default()
        }) }
        // ... rest of the app
    }
}
```

## Per-platform behavior

| Target | Mechanism |
| --- | --- |
| macOS | `NSToolbar` on the main window. Buttons become `NSToolbarItem`s (icon = SF Symbol), `Separator`/`Space`/`FlexibleSpace` map to the matching system item identifiers. Unmounting takes it off the window. |
| Windows | A `ToolbarWindow32` (Common Controls) child of the main window, docked at the top (`CCS_TOP`) and kept window-wide on every `WM_SIZE`. It covers the top of the client area, so the in-tree view takes its height: mount it first in the root column. Buttons route through `WM_COMMAND` on the main window's procedure, which the SDK chains. Label-only (no `TB_SETIMAGELIST` icons). |
| GTK4 (Linux) | A `GtkHeaderBar` installed as the window titlebar via `set_titlebar`. Icons unwired (SF Symbol names don't map to Freedesktop icon names). Unmounting gives the window its default titlebar back. |
| GPU host (`host-winit`) | macOS and Windows as above: the host records its window. Under X11 or Wayland there is no toolkit to put a header bar in, so nothing is drawn. |
| iOS / Android / web / terminal / ESP / CPU | No main window: an empty view, and `items` is never evaluated. |

## Upgrading from 15.x

- `toolbar::flush_pending` is gone. Clicks flush through the host now, so
  delete the call.
- The in-tree node is an empty view, not an `External` placeholder. On
  Windows it takes the toolbar's height, so mount the toolbar first in the
  root column.
- The toolbar draws on the GPU host too.

## Reactive items

[`ToolbarProps::items`] is a `Box<dyn Fn() -> Vec<ToolbarItem>>`. The
handler wraps the call in a `runtime_world::effect`, so reading a
signal inside the closure makes the toolbar rebuild when that signal
changes — the same reactive shape as `webview::url`. Initial visibility is
set via [`ToolbarProps::visible`]; runtime visibility changes go through
[`ToolbarHandle::set_visible`].

## Items

Build items with the constructor helpers, not the enum directly — the
builder shape leaves room to grow optional fields (tooltip, badge, custom
view) without breaking call sites:

- [`ToolbarItem::button`] → [`ToolbarButton`] — chain
  [`.icon(...)`](ToolbarButton::icon), [`.tooltip(...)`](ToolbarButton::tooltip),
  [`.on_click(...)`](ToolbarButton::on_click). `Into<ToolbarItem>` lets you
  mix builders and raw variants in one `vec![]`.
- [`ToolbarItem::separator`], [`ToolbarItem::space`],
  [`ToolbarItem::flexible_space`] — divider, fixed gap, and a flex gap that
  pushes following items to the trailing edge.

## Imperative ops

Bind a [`ToolbarHandle`] via [`ToolbarBind::bind`] to drive ops after
mount:

```rust
let r: Ref<ToolbarHandle> = /* … */;
ui! { { toolbar::Toolbar(props).bind(r) } }
// later:
r.with(|h| h.set_visible(false));
```

## Registration and click flushing

`register` installs one mount handler for every host. It makes an empty
view for the tree, then asks the platform leg (`src/macos.rs`,
`src/windows.rs`, `src/linux.rs`) to draw a toolbar on the main window.
The leg answers `None` when there is none, and then the items closure
never runs.

Every button `on_click` is wrapped so `runtime_shared::host::request_flush`
runs after the author code returns. Native target-action, `WM_COMMAND` and
`connect_clicked` all fire outside the runtime's own dispatch sites, so an
unwrapped click would leave a signal write staged until something else
flushed. Each backend installs its flush at start.

[`ToolbarProps::items`]: src/lib.rs
[`ToolbarProps::visible`]: src/lib.rs
[`ToolbarHandle`]: src/lib.rs
[`ToolbarHandle::set_visible`]: src/lib.rs
[`ToolbarBind::bind`]: src/lib.rs
[`ToolbarItem::button`]: src/lib.rs
[`ToolbarItem::separator`]: src/lib.rs
[`ToolbarItem::space`]: src/lib.rs
[`ToolbarItem::flexible_space`]: src/lib.rs
[`ToolbarButton`]: src/lib.rs
[`ToolbarButton::icon`]: src/lib.rs
[`ToolbarButton::tooltip`]: src/lib.rs
[`ToolbarButton::on_click`]: src/lib.rs

## Testing checklist

Manual verification per backend — an unchecked **native** box means the code
compiles for that target but isn't confirmed on real hardware yet. Tick each
item as you exercise it. This primitive is a real widget only on macOS; every
other target renders a zero-size no-op, so most checks verify the *absence* is
clean.

**Automated**
- [x] `cargo test -p toolbar`: the no-window op log, plus the drawn path
  (items follow a signal, a click flushes, the tree reserves the height,
  unmounting detaches) against a recording leg
- [x] `cargo clippy -p toolbar --target x86_64-pc-windows-gnu`
- [ ] `cargo check -p toolbar --target x86_64-unknown-linux-gnu` (needs
  GTK4 dev libs; run in the Linux test container)

**Rendering / behavior**
- [x] **macOS (AppKit host)**: `cargo run -p toolbar-demo`. An `NSToolbar`
  shows Increment / Reset / Count; clicking Increment updates "Count: N"
  at once.
- [x] **macOS (GPU host)**: `cargo run -p toolbar-demo -- --gpu`, same check.
- [ ] **Windows**: not yet run. The toolbar docks at the top, the content
  starts below it, clicks fire, and it stays window-wide on resize.
- [ ] **GTK4 (Linux)**: not yet run. A HeaderBar replaces the window
  titlebar with the `items`; clicking fires `on_click`.
- [ ] **iOS / Android / web / terminal**: nothing visible and no layout
  artifact wherever the `Toolbar(...)` is mounted.
