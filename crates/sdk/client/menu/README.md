# `menu`

Installs the OS-level **system menu bar** — `NSApplication.mainMenu` on
macOS (the bar at the top of the screen), `HMENU` via `SetMenu` on the
main window on Windows, a `GtkPopoverMenuBar` on GTK, the keyboard-shortcut
menu on iPad. It takes no backend: the bar goes on `NSApp` or on the
host's main window (`runtime_shared::host::main_window`), so the same call
works on the native hosts and the GPU host. Where there is no menu bar
(Android, web, terminal, a host with no toolkit window), [`install`] does
nothing.

Unlike most SDKs in this directory, `menu` is **not** a
rendered primitive at all — it's a plain Rust capability API. The
system menu bar is process-level chrome: there's exactly one, it lives
outside every window's view tree, and the OS treats it as application
state. It has no in-tree size/layout/parent, so a primitive would be the
wrong model.

Call it on the UI thread once the host has made its window: the root
component's body, or the boot entry's registration closure.

```rust
#[component]
fn App() -> Element {
    menu::install(menu::MenuBarSpec {
        menus: vec![
            menu::Menu::new("File").items(vec![
                menu::MenuItem::command("New")
                    .shortcut(menu::Shortcut::cmd('n'))
                    .on_click(|| log::info!("new!"))
                    .into(),
                menu::MenuItem::separator(),
                menu::MenuItem::command("Quit")
                    .shortcut(menu::Shortcut::cmd('q'))
                    .on_click(|| std::process::exit(0))
                    .into(),
            ]),
            menu::Menu::new("Edit").items(vec![
                menu::MenuItem::command("Undo")
                    .shortcut(menu::Shortcut::cmd('z'))
                    .on_click(|| log::info!("undo"))
                    .into(),
            ]),
        ],
    });
    ui! { /* … */ }
}
```

For a bar that depends on signals (Save enabled only while dirty, a
recent-files submenu), [`install_reactive`] takes a closure and
re-installs the bar whenever a signal it read changes. It must be called
where an effect can be created (a component body).

Each `on_click` runs on the UI thread, and the signal writes it makes
commit as soon as it returns.

Upgrading from 15.x: `menu::install(backend, spec)` is now
`menu::install(spec)`, and `install_reactive` likewise drops its backend
argument. Drop the `with_global_backend` wrapper around the call.

## Per-platform behavior

| Target | Mechanism |
| --- | --- |
| macOS | `NSApplication.mainMenu`, on the AppKit host and the GPU host. Shortcuts map to `NSMenuItem.keyEquivalent` + `keyEquivalentModifierMask`. |
| Windows | `HMENU` via `SetMenu` on the main window, on the Win32 host and the GPU host. Clicks come back as `WM_COMMAND` through a chained window procedure. Shortcuts show in the label; pressing one needs an accelerator table no host has yet. |
| Linux (GTK) | `GtkPopoverMenuBar` above the window's content, GTK host only (the GPU host's X11/Wayland window has no toolkit to add a bar to). |
| iOS | UIKit menu builder. `install` stores the spec and forces a UIKit rebuild; the host's `buildMenuWithBuilder:` must forward to `apply_to_builder`. |
| Android / web / terminal / ESP / CPU | No-op — no menu bar exists. |

## Menu structure

- [`MenuBarSpec`] — the top-level `Vec<Menu>`. On macOS the **first**
  menu is conventionally the application menu (About / Preferences /
  Quit); most apps pass `Menu::new("")` first so macOS substitutes the
  process name.
- [`Menu`] — one dropdown. [`Menu::new`] + [`Menu::items`].
- [`MenuItem`] — a [`Command`](MenuItem::Command), a
  [`Separator`](MenuItem::Separator), or a nested
  [`Submenu`](MenuItem::Submenu). Build commands with
  [`MenuItem::command`] → [`MenuCommand`], chaining
  [`.shortcut(...)`](MenuCommand::shortcut),
  [`.on_click(...)`](MenuCommand::on_click),
  [`.enabled(...)`](MenuCommand::enabled).

## Shortcuts

[`Shortcut`] pairs a key char with a [`Modifiers`] bitmask. The
constructors keep author code cross-platform: [`Shortcut::cmd`] is ⌘ on
macOS and `Ctrl` on Windows/Linux (the platform's primary modifier), so
the same declaration ports without forking. [`Shortcut::ctrl`] is the
literal Control key everywhere. Compose extra modifiers with
[`Shortcut::with`] or the `|` operator on [`Modifiers`].

[`install`]: src/lib.rs
[`install_reactive`]: src/lib.rs
[`MenuBarSpec`]: src/lib.rs
[`Menu`]: src/lib.rs
[`Menu::new`]: src/lib.rs
[`Menu::items`]: src/lib.rs
[`MenuItem`]: src/lib.rs
[`MenuItem::command`]: src/lib.rs
[`MenuCommand`]: src/lib.rs
[`MenuCommand::shortcut`]: src/lib.rs
[`MenuCommand::on_click`]: src/lib.rs
[`MenuCommand::enabled`]: src/lib.rs
[`Shortcut`]: src/lib.rs
[`Shortcut::cmd`]: src/lib.rs
[`Shortcut::ctrl`]: src/lib.rs
[`Shortcut::with`]: src/lib.rs
[`Modifiers`]: src/lib.rs

## Testing checklist

Manual verification per backend — an unchecked **native** box means the code
compiles for that target but isn't confirmed on real hardware yet. Tick each
item as you exercise it. This is an OS-menu-bar capability, not a rendered
primitive: where there's no menu-bar concept the call is a clean no-op.

**Rendering / behavior**

The bar should show the supplied menus left-to-right; opening a menu shows its
items (commands, separators, submenus); choosing a command fires its `on_click`;
shortcuts display + trigger; `enabled(false)` greys a command out.

- [x] **macOS (AppKit host)** — `NSApplication.mainMenu` shows the menus at the
  top of the screen; choosing File → New in `menu-demo` fires its handler.
- [ ] **macOS (GPU host)** — the same bar over a host-winit window.
- [ ] **Windows** — ⚠️ not yet device-confirmed. `HMENU` via `SetMenu` on the main
  window; a click fires its handler and its writes show.
- [ ] **Linux (GTK)** — ⚠️ not yet device-confirmed. `GtkPopoverMenuBar` above the content.
- [ ] **iOS** — ⚠️ not yet device-confirmed. UIKit menu builder; `install_reactive`
  rebuilds the HUD when a read signal changes.
- [ ] **Android / web / terminal** — `install` is a no-op (no menu bar
  exists); confirm it's a clean no-op (no crash).
