# file-export

Save a file to a **user-chosen** location through the platform's own "save" UI.
The counterpart to [`files`](../files): where `files` writes to app-private
storage the user never sees, `file-export` hands a file to the *user's* file
system at a destination they pick.

```rust
use file_export::{FileExport, SaveRequest, SaveOutcome};

// Export an on-disk file (e.g. a recording from media-writer).
let outcome = FileExport::new()
    .save(SaveRequest::path("clip.mp4", "video/mp4", recording_path))
    .await?;

match outcome {
    SaveOutcome::Saved { location } => { /* user saved it */ }
    SaveOutcome::Cancelled => { /* user dismissed the picker */ }
}
```

`SaveRequest::path(name, mime, path)` copies an existing file (best for media —
no load into memory); `SaveRequest::bytes(name, mime, bytes)` writes in-memory
content (and is the only form supported on web).

## No permission required

Every backend is **user-initiated UI** — the act of picking a location is what
grants access to it. So this SDK needs **no storage permission** on any
platform, unlike broad filesystem access.

## Backends

| Target | Mechanism |
| --- | --- |
| iOS | `UIDocumentPickerViewController` (export) — "Save to Files" |
| macOS | `NSSavePanel` |
| Android | Storage Access Framework (`ACTION_CREATE_DOCUMENT`) via a Kotlin shim |
| Windows | `IFileSaveDialog` |
| Linux | `xdg-desktop-portal` `FileChooser.SaveFile` (via `ashpd`) |
| web | `showSaveFilePicker()`, with an `<a download>` Blob fallback |

The user dismissing the picker is `SaveOutcome::Cancelled`, **not** an error.

## Composes with media-writer / files

```rust
// 1. record to the app sandbox
let path = recording.stop().await?;                 // media-writer → files
// 2. offer to export it
let local = store.local_path(&path).unwrap();       // real path on native
FileExport::new().save(SaveRequest::path("clip.mp4", "video/mp4", local)).await?;
```

On web there's no path, so read the bytes from the store and use
`SaveRequest::bytes(...)`.

## Verification status

Every backend is **interactive OS UI**, so it can't be host-tested
automatically (a save dialog needs a human to pick a location). Each backend is
**compile-verified** for its target (Apple on host; web/wasm32;
Android/aarch64; Windows/x86_64; Linux/x86_64) and needs **manual** device /
desktop verification — the same posture as the `camera` / `biometrics`
interactive backends.

## Platform notes

- **iOS/macOS** — link `UIKit` / `AppKit` (done in the backend). Sandboxed
  macOS apps get write access to the panel's chosen location automatically.
- **Android** — ships `runtime/kotlin/.../RustFileExport.kt`; the SAF result is
  routed through the shared `io.idealyst.runtime.RustActivityResult` registry,
  so no `MainActivity` edits are needed.
- **Linux** — talks to a running `xdg-desktop-portal`; falls through to an
  error if no portal is present (headless).
- **web** — `showSaveFilePicker` is Chromium-only and secure-context-only. It
  is given one file-type filter built from the suggested name's extension and
  the MIME type (`report.csv` + `text/csv` → `"CSV"`, `{ "text/csv": [".csv"] }`),
  so the Windows save dialog selects that type and keeps the extension even when
  the user retypes the name; without a filter it offers only "All files" and
  saves the name as typed. A name with no extension gets no filter, a missing or
  malformed MIME type is filed under `application/octet-stream`, and a filter
  the browser refuses is dropped and the picker reopened without it. The
  `<a download>` fallback saves to the browser's default download location and
  reports `Saved { location: None }` (no completion signal is exposed).

## Testing checklist

Manual verification per backend — every backend is **interactive OS UI** and is
**compile-verified only** (see [Verification status](#verification-status)
above); a save dialog needs a human to pick a location, so none is host-tested.
Tick each item as you exercise it.

**Automated**
- [x] `cargo test -p file-export` — the web picker's file-type filter (`src/picker_type.rs`): every common export type, MIME normalization, the fallbacks, and the #778 regression (a CSV saved on Windows Edge lost its `.csv`)
- [ ] `cargo build -p file-export --target wasm32-unknown-unknown` — web target compiles
- [x] `cargo test -p file-export --target wasm32-unknown-unknown` (headless Chrome through the workspace runner) — `tests/web_save.rs`: the picker path writes the Blob (stand-in picker) and passes `types` built from the name and MIME type; a name without an extension passes none; a filter the picker refuses with a TypeError is retried without it; dismissal → `Cancelled`; a failed write → `Backend`; no picker → an `<a download>` of a `blob:` URL is clicked; a `Path` source → `Unsupported`

**Behavior**

For each platform: the native save UI appears; the chosen location receives the
bytes (`SaveRequest::path` copies a file, `SaveRequest::bytes` writes in-memory);
dismissing the picker yields `SaveOutcome::Cancelled` (not an error); **no
storage permission prompt** appears.

- [ ] **Web** — `showSaveFilePicker()` (Chromium, secure context) writes to the chosen file; `<a download>` Blob fallback otherwise reports `Saved { location: None }`
- [ ] **iOS** — `UIDocumentPickerViewController` "Save to Files" writes the file
- [ ] **Android** — SAF `ACTION_CREATE_DOCUMENT` (Kotlin shim, routed via `RustActivityResult`) writes the file — no `MainActivity` edits
- [ ] **macOS** — `NSSavePanel` writes the file (sandboxed apps get write access to the chosen location automatically)
- [ ] **Windows / Linux** — `IFileSaveDialog` / `xdg-desktop-portal` `FileChooser.SaveFile` writes the file; headless Linux (no portal) errors honestly

**Security / Permissions**
- [ ] No filesystem/storage permission is requested on any platform — the user picking the location is the grant
