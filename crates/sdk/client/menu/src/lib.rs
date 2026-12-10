//! OS-level menu-bar SDK for the idealyst framework.
//!
//! Installs the system menu bar — **`NSApplication.mainMenu`** on
//! macOS (the bar at the top of the screen, next to the Apple logo);
//! `HMENU` via `SetMenu` on the main window on Windows; a
//! `GtkPopoverMenuBar` above the window's content on GTK; the
//! keyboard-shortcut menu (`UIMenuBuilder`) on iPad. It takes no backend:
//! the bar goes on `NSApp` or on the host's main window
//! (`runtime_shared::host::main_window`), so the same call works on the
//! native hosts and the GPU host. Where there is no menu bar (Android,
//! web, terminal, a host with no toolkit window) [`install`] does nothing.
//!
//! # Why not a rendered primitive?
//!
//! The system menu bar is a process-level chrome surface — there is
//! exactly one, it lives outside every window's view tree, and macOS
//! and Windows both treat it as application state. A scene payload with
//! its own mount handler fits content that has an in-tree position
//! (size, layout, parent); the menu bar has none of those.
//!
//! Instead, the API is a direct call, made from the root component's body
//! (or the boot entry's registration closure):
//!
//! ```ignore
//! #[component]
//! fn App() -> Element {
//!     menu::install(menu::MenuBarSpec {
//!         menus: vec![
//!             menu::Menu::new("File").items(vec![
//!                 menu::MenuItem::command("New")
//!                     .shortcut(menu::Shortcut::cmd('n'))
//!                     .on_click(|| log::info!("new!"))
//!                     .into(),
//!                 menu::MenuItem::separator(),
//!                 menu::MenuItem::command("Quit")
//!                     .shortcut(menu::Shortcut::cmd('q'))
//!                     .on_click(|| std::process::exit(0))
//!                     .into(),
//!             ]),
//!         ],
//!     });
//!     ui! { /* … */ }
//! }
//! ```
//!
//! # Reactive updates
//!
//! [`install`] is a one-shot call — call again with a new spec to
//! swap the bar. For specs that depend on signals (Save enabled only
//! when dirty, recent-files submenu populated from a `Signal<Vec>`,
//! checkmarks on view modes), use [`install_reactive`], which takes a
//! closure and re-installs the bar whenever a signal it read changes.
//!
//! [`install_reactive`] creates a reactive subscription, so it must be called
//! where effect creation is legal — a component body, an effect, or any
//! world-entered build scope. Calling it from a pre-world boot hook or from an
//! event handler panics.
//!
//! # Handlers
//!
//! Each `on_click` runs on the UI thread, and the signal writes it makes
//! commit as soon as it returns (the SDK asks the backend to flush through
//! `runtime_shared::host::request_flush`).
#![deny(missing_docs)]

use std::rc::Rc;

// ============================================================================
// Public API surface
// ============================================================================

/// Top-level menu bar spec. A `Vec<Menu>` of dropdown menus shown
/// across the system menu bar (or the in-window menu bar on Windows /
/// Linux).
///
/// On macOS, convention is that the **first** menu in the list is the
/// "application menu" — the one named after the app, containing
/// About / Preferences / Hide / Quit. The macOS impl doesn't enforce
/// this — if the first menu's title is non-empty, the system displays
/// the supplied title; macOS reserves a hard-coded first slot only when
/// the title is empty (then it substitutes the app's process name).
/// Most apps want `Menu::new("")` as the first entry with the standard
/// app-menu items inside it.
pub struct MenuBarSpec {
    /// The bar's top-level menus, left-to-right. The first entry is
    /// conventionally the application menu on macOS (see the struct
    /// docs).
    pub menus: Vec<Menu>,
}

/// A single dropdown menu in the bar. Title appears in the menu bar
/// (or as a submenu label, when nested). `items` is the dropdown
/// contents.
#[derive(Clone)]
pub struct Menu {
    /// The menu's label — shown in the bar (top-level) or as the
    /// submenu's row text (when nested).
    pub title: String,
    /// The dropdown contents, top-to-bottom.
    pub items: Vec<MenuItem>,
}

impl Menu {
    /// Create an empty menu with the given title. Add rows with
    /// [`items`](Self::items) or by pushing onto [`Menu::items`].
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            items: Vec::new(),
        }
    }

    /// Builder-style setter — replaces the items list. Use when
    /// constructing inline; for assembling incrementally, mutate
    /// `Menu::items` directly.
    pub fn items(mut self, items: Vec<MenuItem>) -> Self {
        self.items = items;
        self
    }
}

/// One row of a dropdown menu. Either a command (the user's
/// callback), a horizontal separator, or a nested submenu.
#[derive(Clone)]
pub enum MenuItem {
    /// A clickable command with an optional shortcut + handler.
    /// Construct via [`MenuItem::command`].
    Command(MenuCommand),
    /// A horizontal divider between command groups.
    Separator,
    /// A nested submenu (the [`Menu`] becomes a fly-out).
    Submenu(Menu),
}

impl MenuItem {
    /// Builder for a clickable command. Chain `.shortcut(...)`,
    /// `.on_click(...)`, `.enabled(false)` to fill in details.
    pub fn command(label: impl Into<String>) -> MenuCommand {
        MenuCommand {
            label: label.into(),
            on_click: None,
            shortcut: None,
            enabled: true,
        }
    }

    /// A divider [`MenuItem`] between command groups.
    pub fn separator() -> Self {
        Self::Separator
    }

    /// Wrap a [`Menu`] as a nested submenu [`MenuItem`].
    pub fn submenu(menu: Menu) -> Self {
        Self::Submenu(menu)
    }
}

impl From<MenuCommand> for MenuItem {
    fn from(c: MenuCommand) -> Self {
        MenuItem::Command(c)
    }
}

/// Builder for a clickable command item. Constructed via
/// [`MenuItem::command`]; use `.into()` (auto via `From`) to lift into
/// a `MenuItem` for inclusion in a `Vec<MenuItem>`.
#[derive(Clone)]
pub struct MenuCommand {
    /// The row's visible text.
    pub label: String,
    /// Handler invoked on the main thread when the command is chosen.
    /// `None` leaves the row inert (but still shown).
    pub on_click: Option<Rc<dyn Fn()>>,
    /// Optional keyboard shortcut shown alongside the label and wired
    /// to the OS's accelerator machinery.
    pub shortcut: Option<Shortcut>,
    /// Whether the command is selectable. `false` greys it out.
    pub enabled: bool,
}

impl MenuCommand {
    /// Set the click handler. Fires on the main thread when the command
    /// is chosen.
    pub fn on_click<F: Fn() + 'static>(mut self, f: F) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    /// Attach a keyboard [`Shortcut`].
    pub fn shortcut(mut self, s: Shortcut) -> Self {
        self.shortcut = Some(s);
        self
    }

    /// Enable or disable the command (`false` greys it out).
    pub fn enabled(mut self, e: bool) -> Self {
        self.enabled = e;
        self
    }
}

/// Keyboard shortcut for a menu command. On macOS this maps to
/// `NSMenuItem.keyEquivalent` (the character) +
/// `NSMenuItem.keyEquivalentModifierMask` (the modifier bitmask).
/// On Windows the equivalent is a `WM_COMMAND` accelerator table; on
/// GTK it's `gtk_application_set_accels_for_action`. The Rust shape
/// abstracts over those backends.
#[derive(Clone, Copy, Debug)]
pub struct Shortcut {
    /// The literal key character (e.g. `'n'`, `'s'`). Combined with
    /// [`modifiers`](Self::modifiers) to form the accelerator.
    pub key: char,
    /// The modifier set held with [`key`](Self::key).
    pub modifiers: Modifiers,
}

impl Shortcut {
    /// `Cmd+<key>` — the default shortcut shape on macOS. On Windows
    /// / Linux this maps to `Ctrl+<key>` (the platform-native primary
    /// modifier), so author code stays cross-platform readable.
    pub fn cmd(key: char) -> Self {
        Self {
            key,
            modifiers: Modifiers::COMMAND,
        }
    }

    /// `Shift+Cmd+<key>` (`Shift+Ctrl+<key>` on Windows/Linux).
    pub fn shift_cmd(key: char) -> Self {
        Self {
            key,
            modifiers: Modifiers::COMMAND | Modifiers::SHIFT,
        }
    }

    /// `Opt+Cmd+<key>` (`Alt+Ctrl+<key>` on Windows/Linux).
    pub fn opt_cmd(key: char) -> Self {
        Self {
            key,
            modifiers: Modifiers::COMMAND | Modifiers::OPTION,
        }
    }

    /// `Ctrl+<key>` — the literal Ctrl key on every platform (distinct
    /// from [`cmd`](Self::cmd), which maps to ⌘ on macOS).
    pub fn ctrl(key: char) -> Self {
        Self {
            key,
            modifiers: Modifiers::CONTROL,
        }
    }

    /// Add extra modifiers to an existing shortcut (OR-combines).
    pub fn with(mut self, m: Modifiers) -> Self {
        self.modifiers = self.modifiers | m;
        self
    }
}

/// Modifier bitflags. Hand-rolled (no `bitflags` crate dep) — the set
/// is tiny and the surface stable.
///
/// On macOS, `Command` maps to the ⌘ key; on Windows / Linux it maps
/// to `Ctrl` (the platform's primary modifier) so cross-platform
/// shortcut declarations port without per-backend forking.
/// `Control` is the literal Ctrl key on every platform; on macOS it
/// stacks on top of `Command` for less-common shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Modifiers(
    /// The raw bitmask. Prefer the named constants
    /// ([`COMMAND`](Self::COMMAND), …) and `|` over constructing this
    /// directly.
    pub u32,
);

impl Modifiers {
    /// No modifiers.
    pub const NONE: Self = Self(0);
    /// The primary command modifier — ⌘ on macOS, `Ctrl` on
    /// Windows/Linux.
    pub const COMMAND: Self = Self(1 << 0);
    /// The Shift key.
    pub const SHIFT: Self = Self(1 << 1);
    /// The Option / Alt key.
    pub const OPTION: Self = Self(1 << 2);
    /// The literal Control key (distinct from [`COMMAND`](Self::COMMAND)
    /// on macOS).
    pub const CONTROL: Self = Self(1 << 3);

    /// `true` if every bit in `other` is set in `self`.
    pub fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
}

impl std::ops::BitOr for Modifiers {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

// ============================================================================
// Installing the bar
// ============================================================================

/// Install (or replace) the app's menu bar. Call it again with a new spec
/// to swap the whole bar.
///
/// Needs no backend: macOS puts the bar on `NSApp`, Windows and GTK on the
/// host's main window (`runtime_shared::host::main_window`), so it works
/// on every desktop host, the GPU host included. Call it on the UI thread
/// once the host has made its window: the root component's body, or the
/// boot entry's registration closure. Where there is no menu bar
/// (Android, web, terminal, a host with no toolkit window) it does nothing.
///
/// Each `on_click` runs on the UI thread, and the writes it makes commit
/// right after it returns.
pub fn install(spec: MenuBarSpec) {
    backend::install(flushing(spec));
}

/// Reactive [`install`]: `spec_fn` runs now and again whenever a signal it
/// read changes, and each result replaces the bar. For a Save that is
/// enabled only while the document is dirty, a recent-files submenu, a
/// checked view mode.
///
/// It creates a reactive subscription that lives as long as the app, so it
/// must be called where effect creation is legal: a component body, an
/// effect, or any world-entered build scope. From a pre-world boot hook or
/// an event handler it panics; use [`install`] there.
///
/// # Example
/// ```ignore
/// // inside the root component's body
/// let is_dirty = signal(false);
/// menu::install_reactive(move || MenuBarSpec {
///     menus: vec![
///         Menu::new("File").items(vec![
///             MenuItem::command("Save")
///                 .enabled(is_dirty.get())
///                 .shortcut(Shortcut::cmd('s'))
///                 .on_click(|| log::info!("save"))
///                 .into(),
///         ]),
///     ],
/// });
/// ```
pub fn install_reactive<F>(spec_fn: F)
where
    F: Fn() -> MenuBarSpec + 'static,
{
    // `.leak()`: the menu bar is app-lifetime, and this is called once.
    runtime_core::watch(move || install(spec_fn())).leak();
}

/// `spec` with every `on_click` followed by a flush. Menu clicks reach the
/// SDK from the platform (AppKit target-action, `WM_COMMAND`, a `GAction`),
/// outside the backend's own event handling, so without the flush a signal
/// written in the handler would stay staged until some later event.
fn flushing(spec: MenuBarSpec) -> MenuBarSpec {
    fn wrap(items: Vec<MenuItem>) -> Vec<MenuItem> {
        items
            .into_iter()
            .map(|item| match item {
                MenuItem::Command(mut cmd) => {
                    cmd.on_click = cmd.on_click.map(|cb| -> Rc<dyn Fn()> {
                        Rc::new(move || {
                            cb();
                            runtime_shared::host::request_flush();
                        })
                    });
                    MenuItem::Command(cmd)
                }
                MenuItem::Submenu(menu) => MenuItem::Submenu(Menu { title: menu.title, items: wrap(menu.items) }),
                MenuItem::Separator => MenuItem::Separator,
            })
            .collect()
    }
    MenuBarSpec {
        menus: spec.menus.into_iter().map(|m| Menu { title: m.title, items: wrap(m.items) }).collect(),
    }
}

// The platform legs. Each takes the spec and nothing else.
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
#[cfg(all(not(test), target_os = "ios"))]
#[path = "ios.rs"]
mod backend;
#[cfg(all(not(test), not(any(target_os = "macos", target_os = "windows", target_os = "linux", target_os = "ios"))))]
mod backend {
    /// No menu bar on this target.
    pub(crate) fn install(_spec: super::MenuBarSpec) {}
}

#[cfg(all(not(test), target_os = "ios"))]
pub use backend::{apply_to_builder, force_rebuild, idealyst_menu_apply_to_builder};

// ============================================================================
// Prelude
// ============================================================================

/// `use menu::prelude::*;` brings the common types into scope.
pub mod prelude {
    pub use super::{
        install, install_reactive, Menu, MenuBarSpec, MenuCommand, MenuItem, Modifiers,
        Shortcut,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_mock::Harness;
    use runtime_core::signal;
    use std::cell::Cell;

    runtime_tls::thread_local! {
        static FLUSHES: Cell<u32> = const { Cell::new(0) };
    }

    fn count_flush() {
        FLUSHES.with(|f| f.set(f.get() + 1));
    }

    fn command(spec: &MenuBarSpec, menu: usize, path: &[usize]) -> MenuCommand {
        let mut items = &spec.menus[menu].items;
        for (depth, &i) in path.iter().enumerate() {
            match &items[i] {
                MenuItem::Command(cmd) if depth == path.len() - 1 => return cmd.clone(),
                MenuItem::Submenu(sub) => items = &sub.items,
                _ => panic!("no command at {path:?}"),
            }
        }
        panic!("empty path")
    }

    /// Regression: a menu click's signal write stayed staged until some
    /// later event, because the click arrives from the platform, outside the
    /// backend's flushing handlers. Every handler, nested ones included,
    /// now asks for a flush after it runs.
    #[test]
    fn regression_menu_clicks_flush_their_writes() {
        backend::reset();
        runtime_shared::backend::install_flush_request(Some(count_flush));
        let clicks = Rc::new(Cell::new(0));
        let (a, b) = (clicks.clone(), clicks.clone());
        install(MenuBarSpec {
            menus: vec![Menu::new("File").items(vec![
                MenuItem::command("New").on_click(move || a.set(a.get() + 1)).into(),
                MenuItem::separator(),
                MenuItem::command("Inert").into(),
                MenuItem::submenu(
                    Menu::new("Recent").items(vec![MenuItem::command("a.txt").on_click(move || b.set(b.get() + 1)).into()]),
                ),
            ])],
        });
        let (new, inert, recent) = backend::with_installed(|specs| {
            let spec = &specs[0];
            (command(spec, 0, &[0]), command(spec, 0, &[2]), command(spec, 0, &[3, 0]))
        });
        assert!(inert.on_click.is_none(), "an inert row stays inert");
        (new.on_click.unwrap())();
        assert_eq!((clicks.get(), FLUSHES.with(Cell::get)), (1, 1), "the handler ran, then the flush");
        (recent.on_click.unwrap())();
        assert_eq!((clicks.get(), FLUSHES.with(Cell::get)), (2, 2), "nested handlers flush too");
        runtime_shared::backend::install_flush_request(None);
    }

    /// `install_reactive` re-installs the bar when a signal its closure read
    /// changes (it was one-shot on Windows, GTK and iOS).
    #[test]
    fn install_reactive_reinstalls_when_a_read_signal_changes() {
        backend::reset();
        host_mock::pump::install_scheduler();
        let h = Harness::new();
        let dirty = h.world.enter(|| {
            let dirty = signal(false);
            install_reactive(move || MenuBarSpec {
                menus: vec![Menu::new("File").items(vec![MenuItem::command("Save").enabled(dirty.get()).into()])],
            });
            dirty
        });
        let enabled = || backend::with_installed(|specs| specs.iter().map(|s| command(s, 0, &[0]).enabled).collect::<Vec<_>>());
        assert_eq!(enabled(), vec![false], "installed at once");
        h.world.enter(|| dirty.set(true));
        h.flush();
        assert_eq!(enabled(), vec![false, true], "re-installed with the new value");
    }
}

