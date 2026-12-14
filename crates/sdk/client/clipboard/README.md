# `clipboard`

Cross-platform access to the **system clipboard** — copy and paste plain
text, and read pasted images and files. Small free functions that map to
each platform's native clipboard API; the surface is identical everywhere,
the platforms diverge only in mechanism.

```rust
use clipboard::{set_text, text};

# async fn demo() -> Result<(), clipboard::ClipboardError> {
set_text("hello").await?;
assert_eq!(text().await?, Some("hello".to_string()));
# Ok(())
# }
```

## What you get

Two `async` free functions over plain text:

- `set_text(text) -> ()` — copy a string onto the clipboard, replacing its
  current contents.
- `text() -> Option<String>` — read the clipboard's text; `None` when it's
  empty or holds only a non-text representation (e.g. an image).

And one synchronous read, for a backend handling a paste itself (a
focusable `view`'s `on_text`): `text_now() -> Option<String>`, the same
read as `text()` without the future (native targets; `None` on web, where
the paste event carries the text).

Failures surface as `ClipboardError`:

- `Backend(String)` — the platform clipboard API failed (a web
  `clipboard-read` permission denial, a missing window, an Obj-C / JNI
  error). The string carries the platform detail.
- `NotSupported` — no backend on this target (a native target that is
  none of web, Apple, Android, Linux, Windows). The real backends report
  live failures as `Backend`.

### Pasted images and files

Four synchronous functions, for a text field's paste hook (it reads them
before its text lands):

- `files() -> Vec<DroppedFile>` — the clipboard's images and files, as the
  same `runtime_shared::DroppedFile` an OS file drop delivers: a copied
  file as its `path`, a copied image as its bytes (`FileBytes` in
  `source`, named `image.png` and the like). Copied files win over the
  icon image a copy in Finder also carries. Empty when it holds only text.
- `has_files() -> bool` / `has_text() -> bool` — what the clipboard holds,
  without reading it (no "Allow Paste" prompt on iOS). A field offers its
  Paste command for an image-only clipboard by `has_files`. `has_files`
  answers on macOS and iOS. `has_text` also answers on Android, from the
  clip's description, so Android 12+ shows no paste toast, and on Linux
  and Windows, where it reads. The GPU engine's touch edit menu offers
  Paste by it.
- `html() -> Option<String>` — the clipboard's HTML (`public.html`), for a
  rich-text field's paste: macOS `NSPasteboard` `stringForType:`, iOS
  `UIPasteboard` as a string or UTF-8 data (a read outside the user's own
  Paste asks "Allow Paste"). `None` on web and Android, whose fields read a
  paste's HTML from the paste event, and on Linux, Windows and other
  targets. The `rich-text` editor reads it on macOS and iOS.

| Target | `files()` |
| --- | --- |
| macOS | `NSPasteboard` file URLs, else `public.png`, else `public.tiff` re-encoded as PNG (`NSBitmapImageRep`; kept as TIFF when it can't be) |
| iOS | `UIPasteboard` file URLs, else the image's PNG or JPEG data, else its `UIImage` re-encoded as PNG. A read outside the user's own Paste asks "Allow Paste" |
| web, Android | empty: their fields read a paste's files from the paste event itself |
| Linux, Windows, other | empty |

Every backend on an OS calls these rather than reading the pasteboard
itself, so a platform's pasteboard code exists once: on macOS the GPU host
(`host-winit`) reads through `files()`, on iOS the native fields' `paste:`
override does. Apps don't call them directly: pasted files reach a field's
`on_paste`, and `file_picker::pasted_files` turns them into `PickedFile`s.

The text functions are `async` for a uniform surface: the web backend
(`navigator.clipboard`) is genuinely Promise-based, while the native
backends do their work synchronously inside the returned future. Every
backend delivers the **same shape** — the platforms diverge in mechanism,
not in the functions you call.

## Per-platform mechanism

| Target | Mechanism |
| --- | --- |
| web (wasm32) | `navigator.clipboard.writeText` / `readText` (web-glue bindings, Promises awaited as `JsFuture`) — runnable; `Backend` error when `navigator.clipboard` is absent (insecure context) |
| iOS / tvOS | `UIPasteboard.generalPasteboard` `setString:` / `string` (objc2) — compile-checked only |
| macOS | `NSPasteboard.generalPasteboard` `clearContents` + `setString:forType:` / `stringForType:` with `public.utf8-plain-text` (objc2) — compile-checked only |
| Android | `ClipboardManager` (`Context.CLIPBOARD_SERVICE`) `setPrimaryClip(ClipData.newPlainText(...))` / `getPrimaryClip().getItemAt(0).coerceToText(context)` via JNI — compile-checked only |
| Linux (desktop) | `arboard` — plain-text `set_text` / `get_text`; covers X11 and Wayland (`wlr-data-control` / GTK) with one crate — runnable under a desktop session |
| Windows | `arboard` — the Win32 clipboard (`CF_UNICODETEXT`); the OS keeps the text after the call returns |
| Other native | `NotSupported` |

The **web** path is the genuinely-runnable backend. The Apple (iOS / tvOS
/ macOS) and Android backends are **compile-checked only** — not yet
verified on a device/emulator. The crate links AppKit on macOS, so
`cargo test` runs the real `NSPasteboard` reads and the TIFF→PNG
conversion (reads only; no test writes the clipboard of the person running
it). On iOS the `files()` path runs in `backend-ios-mobile`'s simulator
test `text_input_paste`, through a named pasteboard
(`use_pasteboard_for_tests`); on macOS `text_now()` runs in
`backend-macos`'s `focusable_view` test through a named `NSPasteboard`.

The **Linux** backend (`arboard`) is runnable under a real desktop session
(X11 or a Wayland compositor). A headless process — no `DISPLAY` /
`WAYLAND_DISPLAY` — can't open a clipboard connection, so `Clipboard::new()`
fails there and surfaces as `Backend`.

On X11/Wayland the clipboard has no independent store — its contents are
served on demand by whichever client owns the selection. Since these are
stateless free functions, `set_text` releases ownership as soon as it
returns, so persistence relies on a running **clipboard manager**
(GNOME/KDE's built-in one, `klipper`, `wl-clip-persist`, …) taking
ownership of the offered text — the standard desktop mechanism. On a bare
session with no manager, the text is gone the instant `set_text` returns
and a later `text()` reads `None`. (We intentionally don't use arboard's
`SetExtLinux::wait()`, which would block the call until another client
claims the clipboard.)

When **this process's own GTK** owns the selection (the user copied from a
GtkEntry or label of the app), a read on GTK's thread takes GTK's
in-process copy (its clipboard's content provider) rather than asking
through arboard: GTK serves the selection from the main loop the read is
blocking, so arboard's request would wait ~24 s and read nothing. The SDK
finds GDK at run time (`dlsym`), so it links no GTK; a process without GTK,
a read off GTK's thread, or another client's selection goes through
arboard. `tests/linux_gtk_selection.rs` checks it under Xvfb.

On **macOS**, a write must `clearContents` first (this bumps the change
count and drops the prior owner's representations) or `setString:forType:`
is a no-op — that's the documented `NSPasteboard` contract. The empty
string read back from web / Android is normalized to `None` so the absent
case matches the native backends' nil.

## Permissions

None — no OS manifest permission on any platform, so this crate declares no
capability and the CLI injects nothing.

On **web**, reading the clipboard (`text()`) requires a user gesture (it
must run in the call stack of a click/keypress) and may prompt for the
`clipboard-read` permission at runtime; a denial — or a call made without a
gesture — surfaces as `ClipboardError::Backend`. That's a runtime browser
concern, not a build-time manifest entry.

## Scope

Writes are plain text only, and `text()` reads plain text. Reading pasted
images and files is `files()`, and pasted HTML `html()` (macOS and iOS). Writing images, rich text,
and multiple simultaneous representations are left to a later,
higher-level SDK rather than baked in here.

**Desktop is in scope**: copy / paste is fundamental there, so Linux
(X11 and Wayland) and Windows share one `arboard` backend.

## Testing checklist

Manual verification per backend — an unchecked **native** box means the code
compiles for that target but isn't confirmed on real hardware yet (see the
verification note above). Tick each item as you exercise it.

**Automated**
- [x] `cargo test -p clipboard` — portable logic (error `Display`), the macOS pasted-file flavour order, and on macOS the real `NSPasteboard` reads, TIFF→PNG and `html()` on a private pasteboard
- [x] iOS `files()` — `backend-ios-mobile`'s `text_input_paste` simulator test (a pasted PNG reaches `on_paste`, `has_text` sees the caption)
- [ ] `cargo build -p clipboard --features catalog` — recipes/docs compile
- [ ] `cargo build -p clipboard --target wasm32-unknown-unknown` — web target

**Behavior**
- [ ] **Web** — `set_text("…")` via the demo, switch to another tab/app, paste (⌘V/Ctrl-V) — the copied text appears; `text()` called inside a user gesture returns it (a denial / no-gesture call surfaces as `Backend`).
- [ ] **iOS** — copy in-app, paste into Notes/another app — matches; `text()` reads back what another app copied.
- [ ] **Android** — copy in-app, paste into another app — matches; `text()` round-trips (empty clipboard → `None`).
- [ ] **macOS** — copy in-app, ⌘V into TextEdit — matches; a second `set_text` after `clearContents` overwrites (not a no-op).
- [x] **Windows** — `regression_windows_clipboard_round_trips_text` (`tests/portable.rs`) round-trips text (including non-ASCII) and reads an empty clipboard as `None`, on a real Windows 11 VM.
- [ ] **Linux** — under a desktop session, `cargo test -p clipboard --test portable -- --ignored` (the `linux_round_trip` test); or copy in-app and Ctrl-V into another app — matches. Headless (no `DISPLAY`/`WAYLAND_DISPLAY`) surfaces as `Backend`.
- [x] **Linux, GTK's own selection** — `regression_gtk_owned_selection_reads_without_waiting` (`tests/linux_gtk_selection.rs`): text set on GTK's clipboard reads back at once on GTK's thread through `text_now()`, `text()` and `has_text()`, under Xvfb in the `idealyst-linux-gtk-test:xtst` image.
