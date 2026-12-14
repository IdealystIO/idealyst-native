//! Linux: the clipboard when this process's own GTK owns it.
//!
//! On X11 and Wayland the clipboard's text lives with whichever client
//! owns the selection and is fetched from it on demand. arboard asks over
//! a display connection of its own and waits for the owner's answer. When
//! the owner is GTK in this same process (text copied from a GtkEntry or a
//! label of the app), GTK answers from its main loop, so a read made on
//! that loop's thread waits for an answer that cannot come until the read
//! returns: 24 s under Xvfb, then nothing.
//!
//! GTK keeps such text in-process, in the clipboard's content provider,
//! so this module reads it there. It finds GTK at run time with `dlsym`
//! rather than linking it: the SDK serves every program on Linux (the
//! GTK backend, the GPU host, a GTK library such as WebKitGTK loaded by
//! one), and only a process that already has GDK loaded can own a GDK
//! selection. GDK is only touched from the thread that owns GLib's
//! default main context (the thread GTK dispatches on, while it
//! dispatches); a read on any other thread cannot block GTK's loop, so
//! it goes through arboard as before.

use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::OnceLock;

type Ptr = *mut c_void;

/// GLib's `GValue`: a `GType` (`gsize`) and two 8-byte data slots.
#[repr(C)]
struct GValue {
    g_type: usize,
    data: [u64; 2],
}

/// `G_TYPE_STRING`: fundamental type 16, shifted by
/// `G_TYPE_FUNDAMENTAL_SHIFT` (2). A fixed part of GLib's ABI.
const G_TYPE_STRING: usize = 16 << 2;

struct Gdk {
    main_context_default: unsafe extern "C" fn() -> Ptr,
    main_context_is_owner: unsafe extern "C" fn(Ptr) -> c_int,
    display_get_default: unsafe extern "C" fn() -> Ptr,
    display_get_clipboard: unsafe extern "C" fn(Ptr) -> Ptr,
    clipboard_is_local: unsafe extern "C" fn(Ptr) -> c_int,
    clipboard_get_content: unsafe extern "C" fn(Ptr) -> Ptr,
    value_init: unsafe extern "C" fn(*mut GValue, usize) -> *mut GValue,
    value_get_string: unsafe extern "C" fn(*const GValue) -> *const c_char,
    value_unset: unsafe extern "C" fn(*mut GValue),
    content_provider_get_value: unsafe extern "C" fn(Ptr, *mut GValue, *mut Ptr) -> c_int,
    error_free: unsafe extern "C" fn(Ptr),
}

// Function pointers into libraries that stay loaded for the process's life.
unsafe impl Send for Gdk {}
unsafe impl Sync for Gdk {}

/// GDK and GLib's entry points, when this process has GTK 4 loaded.
fn gdk() -> Option<&'static Gdk> {
    static GDK: OnceLock<Option<Gdk>> = OnceLock::new();
    GDK.get_or_init(|| {
        fn sym(name: &CStr) -> Option<Ptr> {
            // SAFETY: a lookup in the global symbol scope; no side effects.
            let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
            (!p.is_null()).then_some(p)
        }
        macro_rules! f {
            ($name:literal) => {
                // SAFETY: each symbol is GLib's / GDK's exported function of
                // the signature its field declares (GTK 4 API).
                unsafe { std::mem::transmute::<Ptr, _>(sym($name)?) }
            };
        }
        Some(Gdk {
            main_context_default: f!(c"g_main_context_default"),
            main_context_is_owner: f!(c"g_main_context_is_owner"),
            display_get_default: f!(c"gdk_display_get_default"),
            display_get_clipboard: f!(c"gdk_display_get_clipboard"),
            clipboard_is_local: f!(c"gdk_clipboard_is_local"),
            clipboard_get_content: f!(c"gdk_clipboard_get_content"),
            value_init: f!(c"g_value_init"),
            value_get_string: f!(c"g_value_get_string"),
            value_unset: f!(c"g_value_unset"),
            content_provider_get_value: f!(c"gdk_content_provider_get_value"),
            error_free: f!(c"g_error_free"),
        })
    })
    .as_ref()
}

/// The clipboard's text when this process's GTK owns the selection and
/// this thread is GTK's: `Some(text)` (`Some(None)` when GTK's content has
/// no text form). `None` when a read through arboard is safe: no GTK in the
/// process, no display, another client owns the selection, or this is not
/// GTK's thread.
pub(crate) fn text() -> Option<Option<String>> {
    let g = gdk()?;
    // SAFETY: GLib's default context exists once GLib is loaded; the
    // ownership check is thread-safe. GDK calls follow only on the thread
    // that owns it, which is where GTK runs.
    unsafe {
        if (g.main_context_is_owner)((g.main_context_default)()) == 0 {
            return None;
        }
        let display = (g.display_get_default)();
        if display.is_null() {
            return None;
        }
        let clipboard = (g.display_get_clipboard)(display);
        if clipboard.is_null() || (g.clipboard_is_local)(clipboard) == 0 {
            return None;
        }
        let provider = (g.clipboard_get_content)(clipboard);
        if provider.is_null() {
            return Some(None);
        }
        let mut value = GValue { g_type: 0, data: [0; 2] };
        (g.value_init)(&mut value, G_TYPE_STRING);
        let mut error: Ptr = std::ptr::null_mut();
        let text = if (g.content_provider_get_value)(provider, &mut value, &mut error) != 0 {
            let s = (g.value_get_string)(&value);
            (!s.is_null()).then(|| CStr::from_ptr(s).to_string_lossy().into_owned())
        } else {
            if !error.is_null() {
                (g.error_free)(error);
            }
            None
        };
        (g.value_unset)(&mut value);
        Some(text.filter(|t| !t.is_empty()))
    }
}
