# `app-icon`

The app's icon where the system shows it, changed while the app runs: a
**badge** on it, and a **replacement image**.

```rust
// From anywhere on the UI thread.
app_icon::set_badge(Some(app_icon::Badge::Count(3)));

// In a component: while it is mounted, the badge follows the signal.
app_icon::use_badge(rx!(unread.get().map(app_icon::Badge::Count)));

// A new icon from RGBA pixels; `None` puts the built icon back.
app_icon::set_icon(Some(app_icon::Icon::from_rgba(64, 64, pixels)));

// Whether this run shows it at all.
if app_icon::is_supported(app_icon::Capability::Badge) { /* … */ }
```

## What you get

- `set_badge(Option<Badge>)`: `Badge::Count(n)` or `Badge::Dot`. A count of
  zero shows no badge, the same as `None`.
- `use_badge(badge)`: a badge owned by the calling component's scope. `badge`
  is an `Option<Badge>`, a signal, a memo or an `rx!`. The last mounted one
  shows; when it unmounts the one before it does, and with none the
  `set_badge` value.
- `set_icon(Option<Icon>)`: `Icon::from_rgba(width, height, rgba)`; `None`
  puts the built icon back. The change is not kept after the app quits.
- `set_badge_image(Option<Icon>)`: where a badge is an image laid over the
  icon (Windows), draw it with the app's image instead of the crate's.
- `set_progress(Option<f32>)` / `use_progress(fraction)`: a bar on the icon
  at `0.0..=1.0` (clamped; `None` or not a number hides it). Stacks like the
  badge.
- `request_attention(Attention::Once | Attention::UntilFocused)`: bounce the
  dock icon, flash the taskbar button. Nothing while the app is in front.
- `is_supported(Capability)`: `Badge`, `BadgeDot`, `Icon`, `BadgeImage`,
  `Progress`, `Attention` (the enum is non-exhaustive). `false` means the
  calls for it do nothing.
- `install_app_icon_labels(AppIconLabels)`: the count's text and the words a
  screen reader says for the badge where the platform draws or reads it
  (Windows). English until the app installs its own.

## Per platform

| | Badge | Dot | Icon | Progress | Attention |
|---|---|---|---|---|
| macOS (the AppKit host and the GPU host) | `NSDockTile.badgeLabel` | an empty dock badge | `NSApp.applicationIconImage` | the dock tile drawn by the app: the icon with an `NSProgressIndicator` at its foot | `requestUserAttention` (informational: one bounce; critical: until active) |
| Windows | `ITaskbarList3::SetOverlayIcon`, an overlay the crate draws (a red disk, the count in white) | the disk | `WM_SETICON` on the main window | `ITaskbarList3::SetProgressValue` | `FlashWindowEx` |
| Linux | `com.canonical.Unity.LauncherEntry` `count` on the session bus: KDE, Plank, Dash to Dock (stock GNOME shows nothing) | — | — | LauncherEntry `progress` (same docks) | — |
| iOS | `UNUserNotificationCenter.setBadgeCount` (iOS 16+), once the app has badge permission (ask with `notifications`) | — | — | — | — |
| web | `navigator.setAppBadge`: Chromium and Safari show it for an installed web app only | ✅ | the favicon | — | — |
| Android, terminal, others | — | — | — | — | — |

On Linux the entry is `<GApplication id>.desktop` (the GTK host sets the id):
the dock matches the app by that file. No reader can be detected, so
`is_supported` answers for the bus and the id only.

A native process rendering for the web (a server render) changes nothing.

Call on the UI thread; on macOS a call from another thread is dropped with a
warning.

Design: `docs/proposals/desktop-chrome-sdk.md`.
