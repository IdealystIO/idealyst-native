//! Linux: the GTK window really takes what the crate sets, read back from
//! GTK. One `main` on the thread that ran `gtk::init` (GTK is single
//! threaded); the window is never presented. Without a display it says so
//! and passes, so run it under `xvfb-run`.

#[cfg(target_os = "linux")]
fn main() {
    use gtk4::glib::translate::ToGlibPtr;
    use gtk4::prelude::*;
    use runtime_shared::host::{install_main_window, NativeWindow};
    use window::{is_supported, Capability, Size};

    if gtk4::init().is_err() {
        println!("gtk_window: SKIP (no display)");
        return;
    }
    let w = gtk4::Window::new();
    let raw: *mut gtk4::ffi::GtkWindow = w.to_glib_none().0;
    install_main_window(Some(NativeWindow::Gtk(std::ptr::NonNull::new(raw.cast()).expect("a window"))));

    assert!(is_supported(Capability::Title) && is_supported(Capability::SizeLimits));
    assert!(is_supported(Capability::Resizable) && is_supported(Capability::MinimizeMaximize));
    for c in [Capability::MaxSize, Capability::AlwaysOnTop, Capability::Edited, Capability::RepresentedFile] {
        assert!(!is_supported(c), "{c:?}: GTK4 has none");
    }

    window::set_title("Report — Draft");
    assert_eq!(w.title().as_deref(), Some("Report — Draft"));

    window::set_size_limits(Some(Size::new(640.0, 480.0)), Some(Size::new(900.0, 700.0)));
    assert_eq!(w.size_request(), (640, 480), "the minimum, and no maximum in GTK4");
    window::set_size_limits(None, None);
    assert_eq!(w.size_request(), (-1, -1), "lifted");

    window::set_resizable(false);
    assert!(!w.is_resizable());
    window::set_resizable(true);
    assert!(w.is_resizable());

    install_main_window(None);
    assert!(!is_supported(Capability::Title), "the window is gone");
    println!("gtk_window: ok");
}

#[cfg(not(target_os = "linux"))]
fn main() {}
