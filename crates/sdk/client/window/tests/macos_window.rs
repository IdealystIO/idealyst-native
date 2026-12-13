//! macOS: the window really takes what the crate sets, read back from
//! AppKit.
//!
//! A plain `main` (no test harness) because AppKit is main-thread only and
//! the harness runs tests on worker threads. It makes an `NSWindow` and never
//! orders it on screen, so nothing appears.

#[cfg(target_os = "macos")]
fn main() {
    use std::path::PathBuf;

    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send, msg_send_id};
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
    use runtime_shared::host::{install_main_window, NativeWindow};
    use window::{is_supported, Capability, Size};

    // Titled | Closable | Miniaturizable | Resizable.
    const STYLE: usize = 1 | (1 << 1) | (1 << 2) | (1 << 3);
    const BACKING_BUFFERED: usize = 2;

    unsafe {
        let _: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(800.0, 600.0));
        let w: Retained<AnyObject> = msg_send_id![
            msg_send_id![class!(NSWindow), alloc],
            initWithContentRect: rect,
            styleMask: STYLE,
            backing: BACKING_BUFFERED,
            defer: Bool::YES
        ];
        // The test owns the window; AppKit must not free it on close.
        let _: () = msg_send![&*w, setReleasedWhenClosed: Bool::NO];
        let ptr = std::ptr::NonNull::new(Retained::as_ptr(&w) as *mut std::ffi::c_void).expect("a window");
        assert!(!is_supported(Capability::Title), "no window installed yet");
        install_main_window(Some(NativeWindow::AppKit(ptr)));

        for c in [
            Capability::Title,
            Capability::RepresentedFile,
            Capability::Edited,
            Capability::SizeLimits,
            Capability::MaxSize,
            Capability::Resizable,
            Capability::AlwaysOnTop,
            Capability::MinimizeMaximize,
        ] {
            assert!(is_supported(c), "{c:?}");
        }

        window::set_title("Report — Draft");
        let title: Retained<NSString> = msg_send_id![&*w, title];
        assert_eq!(title.to_string(), "Report — Draft");

        window::set_edited(true);
        let edited: bool = msg_send![&*w, isDocumentEdited];
        assert!(edited, "the edited dot is on");
        window::set_edited(false);
        let edited: bool = msg_send![&*w, isDocumentEdited];
        assert!(!edited);

        window::set_represented_file(Some(PathBuf::from("/tmp/report.txt")));
        let url: *mut AnyObject = msg_send![&*w, representedURL];
        let path: Retained<NSString> = msg_send_id![url, path];
        assert_eq!(path.to_string(), "/tmp/report.txt");
        window::set_represented_file(None);
        let url: *mut AnyObject = msg_send![&*w, representedURL];
        assert!(url.is_null(), "None clears it");

        // A minimum larger than the window grows it at once.
        window::set_size_limits(Some(Size::new(900.0, 640.0)), Some(Size::new(1200.0, 900.0)));
        let min: NSSize = msg_send![&*w, contentMinSize];
        let max: NSSize = msg_send![&*w, contentMaxSize];
        assert_eq!((min.width, min.height, max.width, max.height), (900.0, 640.0, 1200.0, 900.0));
        let view: *mut AnyObject = msg_send![&*w, contentView];
        let frame: NSRect = msg_send![view, frame];
        assert_eq!((frame.size.width, frame.size.height), (900.0, 640.0), "brought inside the limits");
        window::set_size_limits(None, None);
        let max: NSSize = msg_send![&*w, contentMaxSize];
        assert!(max.width > 1.0e30, "no maximum");

        window::set_resizable(false);
        let mask: usize = msg_send![&*w, styleMask];
        assert_eq!(mask & (1 << 3), 0, "not resizable");
        window::set_resizable(true);
        let mask: usize = msg_send![&*w, styleMask];
        assert_ne!(mask & (1 << 3), 0);

        window::set_always_on_top(true);
        let level: isize = msg_send![&*w, level];
        assert_eq!(level, 3, "floating");
        window::set_always_on_top(false);
        let level: isize = msg_send![&*w, level];
        assert_eq!(level, 0);

        // Frames: the content view spans a transparent, untitled title bar;
        // frameless hides the traffic lights; standard puts it all back.
        use window::{Frame, Insets};
        let insets = || runtime_core::__with_fresh_world(|| window::system_button_insets().get());
        let button_hidden = |kind: usize| -> bool {
            let b: *mut AnyObject = msg_send![&*w, standardWindowButton: kind];
            msg_send![b, isHidden]
        };
        assert!(is_supported(Capability::Frame(Frame::HiddenTitleBar)) && is_supported(Capability::DragRegion));
        window::set_frame(Frame::HiddenTitleBar);
        let mask: usize = msg_send![&*w, styleMask];
        assert_ne!(mask & (1 << 15), 0, "full-size content view");
        let transparent: bool = msg_send![&*w, titlebarAppearsTransparent];
        let visibility: isize = msg_send![&*w, titleVisibility];
        assert!(transparent && visibility == 1, "a transparent, untitled title bar");
        assert!(!button_hidden(0), "the traffic lights stay");
        let i = insets();
        assert!(i.top > 20.0 && i.top < 60.0, "the title bar's height: {i:?}");
        assert!(i.left > 50.0 && i.left < 120.0, "past the traffic lights: {i:?}");
        let view: *mut AnyObject = msg_send![&*w, contentView];
        let content: NSRect = msg_send![view, frame];
        let frame: NSRect = msg_send![&*w, frame];
        assert_eq!(content.size.height, frame.size.height, "the content runs under the title bar");

        window::set_frame(Frame::Frameless);
        assert!(button_hidden(0) && button_hidden(1) && button_hidden(2), "no system buttons");
        let key: bool = msg_send![&*w, canBecomeKeyWindow];
        assert!(key, "still takes keys");
        assert_eq!(insets(), Insets::default());

        window::set_frame(Frame::Standard);
        let mask: usize = msg_send![&*w, styleMask];
        let visibility: isize = msg_send![&*w, titleVisibility];
        assert!(mask & (1 << 15) == 0 && visibility == 0 && !button_hidden(0));
        assert_eq!(insets(), Insets::default());

        // Backdrop: an effect view under the content view, a clear
        // non-opaque window and a see-through GPU surface; none takes it all
        // back.
        use window::Backdrop;
        assert!(is_supported(Capability::Backdrop(Backdrop::Material)));
        // AppKit keeps effect views of its own there (the title bar's):
        // only the backdrop materials are ours.
        let effect = || -> Option<isize> {
            let content: *mut AnyObject = msg_send![&*w, contentView];
            let frame_view: *mut AnyObject = msg_send![content, superview];
            let subviews: *mut AnyObject = msg_send![frame_view, subviews];
            let n: usize = msg_send![subviews, count];
            (0..n).find_map(|i| {
                let v: *mut AnyObject = msg_send![subviews, objectAtIndex: i];
                let is_effect: bool = msg_send![v, isKindOfClass: class!(NSVisualEffectView)];
                let material: isize = if is_effect { msg_send![v, material] } else { -1 };
                (material == 12 || material == 13).then_some(material)
            })
        };
        window::set_backdrop(Backdrop::Material);
        assert_eq!(effect(), Some(12), "the window-background material");
        let opaque: bool = msg_send![&*w, isOpaque];
        assert!(!opaque && runtime_shared::host::window_transparent());
        window::set_backdrop(Backdrop::Blur);
        assert_eq!(effect(), Some(13), "the HUD material, the same view");
        window::set_backdrop(Backdrop::None);
        assert_eq!(effect(), None);
        let opaque: bool = msg_send![&*w, isOpaque];
        assert!(opaque && !runtime_shared::host::window_transparent());

        install_main_window(None);
        assert!(!is_supported(Capability::Title), "the window is gone");
        drop(w);
    }
    println!("macos_window: ok");
}

#[cfg(not(target_os = "macos"))]
fn main() {}
