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

        new_controls(&w);

        install_main_window(None);
        assert!(!is_supported(Capability::Title), "the window is gone");
        drop(w);
    }
    println!("macos_window: ok");
}

/// What a custom window bar needs: close, the state signals, the traffic
/// lights placed for a taller bar, the tinted standard bar, and a
/// double-click in a drag region.
#[cfg(target_os = "macos")]
unsafe fn new_controls(w: &objc2::runtime::AnyObject) {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use host_mock::Harness;
    use objc2::runtime::{AnyObject, Bool, ClassBuilder, Sel};
    use objc2::{class, msg_send, sel};
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
    use runtime_core::{ui, TouchPhase, TouchPoint};
    use window::{is_supported, Capability, DragRegion, Frame, Insets, SystemButtonPlacement};

    host_mock::pump::install_scheduler();
    let h = Harness::new();

    // Close goes through windowShouldClose:, with every frame (the
    // frameless one has its buttons hidden). A delegate that refuses keeps
    // the window and counts the asks.
    static ASKS: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn should_close(_this: &AnyObject, _cmd: Sel, _sender: *mut AnyObject) -> Bool {
        ASKS.fetch_add(1, Ordering::SeqCst);
        Bool::NO
    }
    let mut builder = ClassBuilder::new("WindowTestRefusingDelegate", class!(NSObject)).expect("a new class");
    builder.add_method(sel!(windowShouldClose:), should_close as extern "C" fn(_, _, _) -> _);
    let refusing: *mut AnyObject = msg_send![builder.register(), new];
    let _: () = msg_send![w, setDelegate: refusing];
    assert!(is_supported(Capability::Close));
    for frame in [Frame::Standard, Frame::HiddenTitleBar, Frame::Frameless] {
        window::set_frame(frame);
        window::close();
    }
    assert_eq!(ASKS.load(Ordering::SeqCst), 3, "the delegate was asked each time");
    let _: () = msg_send![w, setDelegate: std::ptr::null::<AnyObject>()];
    window::set_frame(Frame::Standard);

    // The state signals hear the window's own notifications: zoom posts a
    // resize, and the signal follows it.
    assert!(is_supported(Capability::State));
    let (maximized, active) = h.world.enter(|| (window::is_maximized(), window::is_active()));
    let zoomed = || -> bool { msg_send![w, isZoomed] };
    assert_eq!(h.world.enter(|| maximized.get()), zoomed());
    assert!(!h.world.enter(|| active.get()), "a window never shown is neither key nor main");
    window::maximize();
    h.flush();
    assert!(zoomed(), "zoom works on a window never shown");
    assert!(h.world.enter(|| maximized.get()), "heard from the resize notification");
    window::restore();
    h.flush();
    assert!(!h.world.enter(|| maximized.get()), "and back");

    // The traffic lights, centred in a 52 px bar 20 px from the edge, hold
    // through a resize and an appearance change, which lay the title bar
    // out again; the insets report them where they are; lifting the
    // placement gives them back their place.
    assert!(is_supported(Capability::SystemButtonPlacement));
    let content = || -> *mut AnyObject { msg_send![w, contentView] };
    // The close button's left edge and its centre's distance from the top.
    let close_button = || -> (f64, f64) {
        let b: *mut AnyObject = msg_send![w, standardWindowButton: 0usize];
        let parent: *mut AnyObject = msg_send![b, superview];
        let frame: NSRect = msg_send![b, frame];
        let r: NSRect = msg_send![content(), convertRect: frame, fromView: parent];
        let bounds: NSRect = msg_send![content(), bounds];
        (r.origin.x, bounds.size.height - (r.origin.y + r.size.height / 2.0))
    };
    let insets = h.world.enter(window::system_button_insets);
    window::set_frame(Frame::HiddenTitleBar);
    let (system_x, system_centre) = close_button();
    window::set_system_button_placement(Some(SystemButtonPlacement::centered_in(52.0).leading(20.0)));
    let placed = |when: &str| {
        let (x, centre) = close_button();
        assert!((x - 20.0).abs() < 0.5, "{when}: the leading margin, got x {x}");
        assert!((centre - 26.0).abs() < 1.0, "{when}: centred in the bar, got {centre} from the top");
    };
    placed("placed");
    h.flush();
    let i = h.world.enter(|| insets.get());
    assert_eq!(i.top, 52.0, "{i:?}");
    assert!(i.left > 20.0 + 3.0 * 12.0 + 20.0 && i.left < 140.0, "past the moved buttons: {i:?}");
    let _: () = msg_send![w, setContentSize: NSSize::new(1000.0, 700.0)];
    let _: () = msg_send![w, layoutIfNeeded];
    placed("after a resize");
    let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
    let dark = NSString::from_str("NSAppearanceNameDarkAqua");
    let dark: *mut AnyObject = msg_send![class!(NSAppearance), appearanceNamed: &*dark];
    let _: () = msg_send![app, setAppearance: dark];
    let _: () = msg_send![w, layoutIfNeeded];
    placed("after an appearance change");
    let _: () = msg_send![app, setAppearance: std::ptr::null::<AnyObject>()];
    window::set_frame(Frame::Standard);
    window::set_frame(Frame::HiddenTitleBar);
    placed("after a frame change");
    window::set_system_button_placement(None);
    let (x, centre) = close_button();
    assert!((x - system_x).abs() < 0.5 && (centre - system_centre).abs() < 0.5, "back in place: {x}, {centre}");
    h.flush();
    assert!(h.world.enter(|| insets.get()).top < 52.0);
    window::set_frame(Frame::Standard);
    h.flush();
    assert_eq!(h.world.enter(|| insets.get()), Insets::default());

    // The tint: a transparent title bar with a coloured view under the title
    // and the buttons, drawn dark for a dark colour; only with the standard
    // frame; gone with None.
    assert!(is_supported(Capability::TitleBarColor));
    let titlebar = || -> *mut AnyObject {
        let b: *mut AnyObject = msg_send![w, standardWindowButton: 0usize];
        msg_send![b, superview]
    };
    let transparent = || -> bool { msg_send![w, titlebarAppearsTransparent] };
    let bottom_view_is_tint = || -> bool {
        let subviews: *mut AnyObject = msg_send![titlebar(), subviews];
        let n: usize = msg_send![subviews, count];
        if n == 0 {
            return false;
        }
        let first: *mut AnyObject = msg_send![subviews, objectAtIndex: 0usize];
        let plain: bool = msg_send![first, isMemberOfClass: class!(NSView)];
        let layer: *mut AnyObject = msg_send![first, layer];
        plain && !layer.is_null()
    };
    let appearance_name = || -> Option<String> {
        let a: *mut AnyObject = msg_send![titlebar(), appearance];
        if a.is_null() {
            return None;
        }
        let name: *mut NSString = msg_send![a, name];
        name.as_ref().map(|n| n.to_string())
    };
    window::set_title_bar_color(Some(runtime_shared::Color("#1e1e2e".into())));
    assert!(transparent() && bottom_view_is_tint(), "tinted");
    assert_eq!(appearance_name().as_deref(), Some("NSAppearanceNameDarkAqua"), "light title on a dark bar");
    let visibility: isize = msg_send![w, titleVisibility];
    assert_eq!(visibility, 0, "the title still shows");
    window::set_frame(Frame::HiddenTitleBar);
    assert!(!bottom_view_is_tint(), "no tint over the app's own header");
    window::set_frame(Frame::Standard);
    assert!(transparent() && bottom_view_is_tint(), "back with the standard frame");
    window::set_title_bar_color(Some(runtime_shared::Color("#f4f4f5".into())));
    assert_eq!(appearance_name().as_deref(), Some("NSAppearanceNameAqua"), "dark title on a light bar");
    window::set_title_bar_color(None);
    assert!(!transparent() && !bottom_view_is_tint() && appearance_name().is_none(), "the system's bar again");

    // A double-click's second press in a drag region does what the reader's
    // setting says (default: zoom), and starts no drag.
    let tree = h.world.enter(|| ui! { DragRegion { text { "Bar" } } });
    let _realized = h.mount(tree);
    h.flush();
    let region = h.shared.touch_handlers.borrow()[0].0;
    let number: isize = msg_send![w, windowNumber];
    let event: *mut AnyObject = msg_send![
        class!(NSEvent),
        mouseEventWithType: 1usize,
        location: NSPoint::new(100.0, 590.0),
        modifierFlags: 0usize,
        timestamp: 0.0f64,
        windowNumber: number,
        context: std::ptr::null::<AnyObject>(),
        eventNumber: 0isize,
        clickCount: 2isize,
        pressure: 1.0f32
    ];
    let _: () = msg_send![app, postEvent: event, atStart: Bool::YES];
    let past: *mut AnyObject = msg_send![class!(NSDate), distantPast];
    let mode = NSString::from_str("kCFRunLoopDefaultMode");
    let got: *mut AnyObject =
        msg_send![app, nextEventMatchingMask: u64::MAX, untilDate: past, inMode: &*mode, dequeue: Bool::YES];
    let clicks: isize = msg_send![got, clickCount];
    assert_eq!(clicks, 2, "the double-click is the event being dispatched");
    let defaults: *mut AnyObject = msg_send![class!(NSUserDefaults), standardUserDefaults];
    let key = NSString::from_str("AppleActionOnDoubleClick");
    let setting: *mut NSString = msg_send![defaults, stringForKey: &*key];
    let setting = setting.as_ref().map(|s| s.to_string());
    let before = zoomed();
    h.touch(region, TouchPhase::Began, TouchPoint::new(100.0, 10.0), 0);
    match setting.as_deref() {
        Some("Minimize") => println!("macos_window: double-click set to minimise here; zoom not checked"),
        Some("None") => assert_eq!(zoomed(), before, "double-click does nothing by the setting"),
        _ => assert_ne!(zoomed(), before, "double-click zooms, by the setting {setting:?}"),
    }
    window::restore();
}

#[cfg(not(target_os = "macos"))]
fn main() {}
