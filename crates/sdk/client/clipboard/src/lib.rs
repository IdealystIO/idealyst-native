//! Cross-platform **system clipboard** access — copy and paste plain text.
//!
//! Two small async free functions over the OS clipboard. The API is the
//! same on every target; the platforms diverge only in *mechanism*, never
//! in the surface you call:
//!
//! - [`set_text`] — copy a string onto the system clipboard.
//! - [`text`] — read the clipboard's text, or `None` when it holds no text
//!   (it's empty or holds a non-text representation like an image).
//!
//! The functions are `async` for a uniform surface: the web backend
//! (`navigator.clipboard`) is genuinely Promise-based, while the native
//! backends do their work synchronously inside the returned future.
//!
//! # Pasted images and files
//!
//! [`files`] reads the clipboard's images and files as the same
//! [`DroppedFile`](runtime_shared::DroppedFile)s an OS file drop delivers
//! (a copied file as its path, a copied image as its bytes), and
//! [`has_files`] / [`has_text`] tell what it holds without reading it.
//! [`html`] reads a copied page's HTML the same way, for a rich-text
//! field's paste.
//! They are synchronous because a text field's paste hook reads them
//! before its text lands. Every backend on an OS calls these (the native
//! field's `paste:` on iOS, the GPU host's paste command on macOS), so a
//! platform's pasteboard code exists once. They read on macOS and iOS;
//! on the web and Android a field's paste event carries its own files, so
//! there they report nothing, as do Linux and Windows.
//!
//! Writing images, rich text, and multiple simultaneous representations
//! is left to a later SDK — see the crate README's *Scope* section.
//!
//! # Permissions
//!
//! None — no OS manifest permission on any platform. On **web**, reading
//! the clipboard ([`text`]) requires a user gesture and may prompt for the
//! `clipboard-read` permission at runtime; a denial surfaces as
//! [`ClipboardError::Backend`]. That's a runtime browser concern, not a
//! build-time manifest entry, so this crate declares no capability.
//!
//! ```ignore
//! use clipboard::{set_text, text};
//!
//! # async fn demo() -> Result<(), clipboard::ClipboardError> {
//! set_text("hello").await?;
//! assert_eq!(text().await?, Some("hello".to_string()));
//! # Ok(())
//! # }
//! ```

#![deny(missing_docs)]


/// Compile-checked usage recipes (docs / MCP catalog). Present only under
/// this crate's `catalog` feature, which also turns on the async driver
/// they spawn on: `runtime-core`'s `catalog` on its own (a docs build, or
/// any dev build) compiles `recipe!` bodies but brings no driver.
#[cfg(feature = "catalog")]
pub mod recipes;

// The macOS pasteboard's flavour order, apart from the Obj-C so it is
// tested on every host.
#[cfg(any(target_os = "macos", test))]
mod pasted;

// Platform-native backends. Exactly one of `web`/`apple`/`android`/`desktop`
// is compiled per target (`desktop` = arboard, for Linux and Windows);
// every remaining native target falls back to the `NotSupported`-returning
// `unsupported` module.
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(all(
    not(target_arch = "wasm32"),
    any(target_os = "ios", target_os = "macos", target_os = "tvos")
))]
mod apple;
#[cfg(all(not(target_arch = "wasm32"), target_os = "android"))]
mod android;
#[cfg(all(not(target_arch = "wasm32"), any(target_os = "linux", target_os = "windows")))]
mod desktop;
// Linux: the text this process's own GTK holds, read in-process.
#[cfg(all(not(target_arch = "wasm32"), target_os = "linux"))]
mod gtk_local;
#[cfg(all(
    not(target_arch = "wasm32"),
    not(any(target_os = "ios", target_os = "macos", target_os = "tvos")),
    not(target_os = "android"),
    not(any(target_os = "linux", target_os = "windows"))
))]
mod unsupported;

// Re-route the public functions to whichever backend this target compiles.
#[cfg(target_arch = "wasm32")]
use web as backend;
#[cfg(all(
    not(target_arch = "wasm32"),
    any(target_os = "ios", target_os = "macos", target_os = "tvos")
))]
use apple as backend;
#[cfg(all(not(target_arch = "wasm32"), target_os = "android"))]
use android as backend;
#[cfg(all(not(target_arch = "wasm32"), any(target_os = "linux", target_os = "windows")))]
use desktop as backend;
#[cfg(all(
    not(target_arch = "wasm32"),
    not(any(target_os = "ios", target_os = "macos", target_os = "tvos")),
    not(target_os = "android"),
    not(any(target_os = "linux", target_os = "windows"))
))]
use unsupported as backend;

/// A clipboard operation failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardError {
    /// The underlying platform clipboard API failed — e.g. a web
    /// `readText` permission denial, a missing window, or an Obj-C / JNI
    /// error. The string carries the platform's detail for logging.
    Backend(String),
    /// The clipboard isn't available on this platform. Returned only on a
    /// native target with no backend (none of web, Apple, Android, Linux,
    /// Windows). The real backends report live failures as
    /// [`Backend`](ClipboardError::Backend) instead.
    NotSupported,
}

impl std::fmt::Display for ClipboardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClipboardError::Backend(msg) => write!(f, "clipboard backend error: {msg}"),
            ClipboardError::NotSupported => {
                write!(f, "clipboard not supported on this platform")
            }
        }
    }
}

impl std::error::Error for ClipboardError {}

/// Copy `text` onto the system clipboard, replacing its current contents.
///
/// On every platform this overwrites whatever was on the clipboard with
/// the given plain-text string.
///
/// # Errors
///
/// Returns [`ClipboardError::Backend`] if the platform clipboard API
/// fails, or [`ClipboardError::NotSupported`] on a target with no backend.
pub async fn set_text(text: &str) -> Result<(), ClipboardError> {
    backend::set_text(text).await
}

/// Read the system clipboard's text.
///
/// Returns `Ok(Some(s))` with the clipboard's text, or `Ok(None)` when the
/// clipboard is empty or holds only a non-text representation (e.g. an
/// image).
///
/// # Errors
///
/// Returns [`ClipboardError::Backend`] if the platform clipboard API fails
/// — on **web** this includes a `clipboard-read` permission denial or a
/// call made without a user gesture — or [`ClipboardError::NotSupported`]
/// on a target with no backend.
pub async fn text() -> Result<Option<String>, ClipboardError> {
    backend::text().await
}

/// The clipboard's text, read now, for a paste a native view handles
/// itself (a focusable `view`'s `on_text`): the same read as [`text`],
/// without the future. `None` when the clipboard holds no text, when the
/// read fails (logged nowhere; a paste that finds nothing does nothing), and
/// on web, whose clipboard read can only be async: a web paste reads its
/// text from the `paste` event instead.
pub fn text_now() -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    return None;
    #[cfg(not(target_arch = "wasm32"))]
    {
        // The native backends do all their work inside the first poll; the
        // API is async for the web's sake.
        let mut future = std::pin::pin!(backend::text());
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        match std::future::Future::poll(future.as_mut(), &mut cx) {
            std::task::Poll::Ready(Ok(text)) => text,
            _ => None,
        }
    }
}

/// The clipboard's images and files, for a text field's paste: a copied
/// file as its path, a copied image as its bytes
/// ([`FileBytes`](runtime_shared::FileBytes) in `source`, named
/// `image.png` and the like). Copied files win over the icon image a copy
/// in Finder also carries. Empty when the clipboard holds only text.
///
/// - **macOS**: `NSPasteboard` file URLs, else `public.png`, else
///   `public.tiff` re-encoded as PNG (kept as TIFF when it can't be).
/// - **iOS**: `UIPasteboard` file URLs, else the image's PNG or JPEG data,
///   else its `UIImage` re-encoded as PNG. iOS asks "Allow Paste" for a
///   read that isn't inside the user's own Paste.
/// - **Web, Android, Linux, Windows, other**: empty. The web and Android
///   fields read a paste's files from their own paste event.
pub fn files() -> Vec<runtime_shared::DroppedFile> {
    #[cfg(all(not(target_arch = "wasm32"), any(target_os = "ios", target_os = "macos", target_os = "tvos")))]
    return apple::files();
    #[cfg(not(all(not(target_arch = "wasm32"), any(target_os = "ios", target_os = "macos", target_os = "tvos"))))]
    return Vec::new();
}

/// Whether the clipboard holds an image or a file, without reading it (so
/// iOS shows no "Allow Paste" prompt). A field offers its Paste command for
/// an image-only clipboard by this. `false` where [`files`] reads nothing.
pub fn has_files() -> bool {
    #[cfg(all(not(target_arch = "wasm32"), any(target_os = "ios", target_os = "macos", target_os = "tvos")))]
    return apple::has_files();
    #[cfg(not(all(not(target_arch = "wasm32"), any(target_os = "ios", target_os = "macos", target_os = "tvos"))))]
    return false;
}

/// Whether the clipboard holds text, without the prompts a read brings:
/// a touch edit menu asks this to decide whether to offer Paste.
///
/// - **macOS / iOS**: the pasteboard's types (`hasStrings` on iOS), so no
///   "Allow Paste" prompt or "pasted from" banner.
/// - **Android**: the clip's description (`hasPrimaryClip` +
///   `hasMimeType("text/*")`), so no Android 12+ paste toast.
/// - **Linux / Windows**: a read through arboard, which prompts nothing.
/// - **Web, other**: `false`; [`text`] is the way to find out.
pub fn has_text() -> bool {
    #[cfg(all(not(target_arch = "wasm32"), any(target_os = "ios", target_os = "macos", target_os = "tvos")))]
    return apple::has_text();
    #[cfg(all(not(target_arch = "wasm32"), target_os = "android"))]
    return android::has_text();
    #[cfg(all(not(target_arch = "wasm32"), any(target_os = "linux", target_os = "windows")))]
    return desktop::has_text();
    #[cfg(not(all(
        not(target_arch = "wasm32"),
        any(target_os = "ios", target_os = "macos", target_os = "tvos", target_os = "android", target_os = "linux", target_os = "windows")
    )))]
    return false;
}

/// The clipboard's HTML (`public.html`), for a rich-text field's paste: a
/// copied web page or document as markup, which the field turns into its
/// own formatting. `None` when the clipboard holds no HTML. Synchronous,
/// like [`files`], so a paste hook reads it before the text lands.
///
/// - **macOS**: `NSPasteboard` `stringForType: public.html`.
/// - **iOS**: `UIPasteboard` `public.html`, as a string or UTF-8 data. iOS
///   asks "Allow Paste" for a read that isn't inside the user's own Paste.
/// - **Web, Android, Linux, Windows, other**: `None`. The web and Android
///   fields read a paste's HTML from their own paste event.
pub fn html() -> Option<String> {
    #[cfg(all(not(target_arch = "wasm32"), any(target_os = "ios", target_os = "macos", target_os = "tvos")))]
    return apple::html();
    #[cfg(not(all(not(target_arch = "wasm32"), any(target_os = "ios", target_os = "macos", target_os = "tvos"))))]
    return None;
}

/// Make the Apple reads ([`files`], [`has_files`], [`has_text`], [`html`],
/// [`text`] and [`text_now`]) go to `pasteboard` (a
/// `UIPasteboard*` or `NSPasteboard*`, retained by the caller for as long as
/// it is set; null restores the general one), on this thread. For tests
/// only. On iOS a read of the general pasteboard that isn't a user's Paste
/// asks "Allow Paste", which a headless test process can't answer, so the
/// read never returns; on macOS a test that pastes must not read or replace
/// what the person running it copied. A named pasteboard does neither.
#[cfg(all(not(target_arch = "wasm32"), any(target_os = "ios", target_os = "tvos", target_os = "macos")))]
#[doc(hidden)]
pub fn use_pasteboard_for_tests(pasteboard: *mut std::ffi::c_void) {
    apple::use_pasteboard_for_tests(pasteboard.cast());
}
