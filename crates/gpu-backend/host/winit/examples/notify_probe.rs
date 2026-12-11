//! A one-shot probe of the `notifications` SDK under the GPU host on macOS:
//! does a host-winit window get its notification permission asked and its
//! banner shown, like an AppKit app does?
//!
//! UserNotifications only works inside an app bundle, and how macOS treats
//! the app depends on how the bundle is signed, so this can't be a
//! `cargo test`: `notify_probe.sh` beside it builds this example,
//! wraps it in a `.app`, launches it once with `open` and prints what it
//! logged. The window shows the OS's permission prompt the first time.
//!
//! It logs, on stderr: the bundle id, the permission status before asking,
//! `notifications::authorize()`'s answer, the class of the notification
//! center's delegate (the SDK's, when `init` ran), and what `notify()`
//! returned. Then it exits.

#[cfg(target_os = "macos")]
fn main() {
    use std::rc::Rc;

    use host_winit::DeviceProfile;
    use render_wgpu::NativeSkin;
    use runtime_shared::{ColorScheme, Platform};
    use runtime_vocabulary::{text, view};

    let profile = DeviceProfile {
        logical_size: (420, 160),
        position: Some((40, 40)),
        title: "notify_probe".to_string(),
        color_scheme: ColorScheme::Light,
    };
    let skin = Rc::new(NativeSkin::new(Platform::MacOs));
    let result = host_winit::run(profile, skin, || {
        runtime_shared::driver::spawn_detached(probe());
        view().child(text().content("Posting a test notification…".to_string())).build()
    });
    if let Err(e) = result {
        eprintln!("[probe] failed to boot: {e}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "macos")]
async fn probe() {
    use notifications::{Notification, NotifyError};
    use permissions::Permission;

    eprintln!("[probe] bundle id: {:?}", bundle_id());
    eprintln!("[probe] status before: {:?}", permissions::status(Permission::Notifications).await);
    notifications::init();
    eprintln!("[probe] center delegate: {:?}", center_delegate_class());
    let status = notifications::authorize().await;
    eprintln!("[probe] authorize: {status:?}");
    let posted: Result<_, NotifyError> =
        notifications::notify(Notification::new("notify_probe", "A banner from the GPU host")).await;
    eprintln!("[probe] notify: {posted:?}");
    // Long enough to see the banner before the window goes.
    std::thread::sleep(std::time::Duration::from_secs(3));
    std::process::exit(0);
}

#[cfg(target_os = "macos")]
fn bundle_id() -> Option<String> {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    unsafe {
        let bundle: *mut AnyObject = msg_send![objc2::class!(NSBundle), mainBundle];
        let ident: *mut AnyObject = msg_send![bundle, bundleIdentifier];
        ns_string(ident)
    }
}

/// The class name of `[UNUserNotificationCenter currentNotificationCenter].delegate`.
#[cfg(target_os = "macos")]
fn center_delegate_class() -> Option<String> {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    bundle_id()?;
    unsafe {
        let center: *mut AnyObject = msg_send![objc2::class!(UNUserNotificationCenter), currentNotificationCenter];
        let delegate: *mut AnyObject = msg_send![center, delegate];
        if delegate.is_null() {
            return None;
        }
        Some((*delegate).class().name().to_string())
    }
}

#[cfg(target_os = "macos")]
unsafe fn ns_string(s: *mut objc2::runtime::AnyObject) -> Option<String> {
    use objc2::msg_send;
    if s.is_null() {
        return None;
    }
    let utf8: *const std::ffi::c_char = msg_send![s, UTF8String];
    (!utf8.is_null()).then(|| std::ffi::CStr::from_ptr(utf8).to_string_lossy().into_owned())
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("notify_probe runs on macOS only");
}
