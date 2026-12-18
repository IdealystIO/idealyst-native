//! Turning an iOS app's interface as a person turns the phone: the Robot's
//! `set_orientation` on every iOS host (the UIKit backend and the GPU shell).
//!
//! The app asks its window scene with
//! `UIWindowScene.requestGeometryUpdate(_:errorHandler:)` (iOS 16, the
//! framework's floor). UIKit rotates the scene, the host view's bounds change,
//! and the host's ordinary layout path pushes the turned size to the viewport:
//! the path a real rotation takes. It works on a simulator and on a device
//! alike, with no simulator-side scripting.
//!
//! An iPad app that supports multitasking can't turn itself (iPadOS ignores
//! the request, without an error): there [`request`] answers `None`, the Robot
//! reports the verb unsupported, and `idealyst test` turns the simulator
//! instead.
//!
//! The request asks for an orientation MASK, so UIKit may pick either
//! landscape side; the scene's view controller must allow it. The generated
//! app's root controller is a plain `UIViewController`, whose default allows
//! portrait and both landscapes on iPhone and every orientation on iPad (the
//! generated Info.plist lists all four).
//!
//! UIKit answers a refusal asynchronously through the error handler, after the
//! request has returned, so the refusal is logged; the Robot client waits for
//! the turned size and reports the size it saw instead.
//!
//! The choices ([`mask`], [`app_can_turn`]) are un-gated so they test on any
//! host; the UIKit call is iOS-only.

/// `UIInterfaceOrientationMask` bits.
const MASK_PORTRAIT: u64 = 1 << 1;
const MASK_LANDSCAPE_LEFT: u64 = 1 << 4;
const MASK_LANDSCAPE_RIGHT: u64 = 1 << 3;

/// The mask a request asks for. Portrait is upright only: an iPhone's
/// controllers don't allow upside-down by default, and a mask with nothing
/// allowed is refused. Landscape is either side, UIKit's pick.
pub fn mask(landscape: bool) -> u64 {
    if landscape {
        MASK_LANDSCAPE_LEFT | MASK_LANDSCAPE_RIGHT
    } else {
        MASK_PORTRAIT
    }
}

/// Whether the app can turn its own interface. An iPad app that supports
/// multitasking (Split View, Stage Manager: every app without
/// `UIRequiresFullScreen`) follows the device's orientation, and iPadOS
/// ignores its geometry requests without an error; only a full-screen iPad
/// app, and any iPhone app, can choose.
pub fn app_can_turn(is_pad: bool, requires_full_screen: bool) -> bool {
    !is_pad || requires_full_screen
}

/// Prepare turning the scene holding `view` (a `UIView`) to landscape or
/// portrait. `None` where the app can't turn itself ([`app_can_turn`]);
/// otherwise the request, to run once the caller has released its own
/// borrows (UIKit lays out and calls back into the host view while it
/// turns). The request's `Err` is a view not yet in a window scene.
#[cfg(target_os = "ios")]
pub fn request(
    view: &objc2::runtime::AnyObject,
    landscape: bool,
) -> Option<Box<dyn FnOnce() -> Result<(), String>>> {
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, msg_send_id};
    use objc2_foundation::{NSObject, NSString};

    if !app_can_turn(is_pad(), requires_full_screen()) {
        return None;
    }
    let window: Option<Retained<NSObject>> = unsafe { msg_send_id![view, window] };
    let scene: Option<Retained<NSObject>> = window.as_ref().and_then(|w| unsafe { msg_send_id![w, windowScene] });
    let (window, scene) = match (window, scene) {
        (Some(w), Some(s)) => (w, s),
        _ => return Some(Box::new(|| Err("the app's view is not in a window scene yet".into()))),
    };
    Some(Box::new(move || {
        unsafe {
            let prefs: Retained<NSObject> = msg_send_id![
                msg_send_id![objc2::class!(UIWindowSceneGeometryPreferencesIOS), alloc],
                initWithInterfaceOrientations: mask(landscape)
            ];
            let name = if landscape { "landscape" } else { "portrait" };
            let refused = RcBlock::new(move |error: *mut AnyObject| {
                let text: Option<Retained<NSString>> =
                    if error.is_null() { None } else { msg_send_id![error, localizedDescription] };
                eprintln!(
                    "[idealyst] set_orientation({name}): UIKit refused the rotation: {}",
                    text.map(|t| t.to_string()).unwrap_or_default()
                );
            });
            let _: () = msg_send![&scene, requestGeometryUpdateWithPreferences: &*prefs, errorHandler: &*refused];
            // The controller re-reads which orientations it allows, so the
            // request is checked against them now rather than at the next
            // device turn.
            let root: Option<Retained<NSObject>> = msg_send_id![&window, rootViewController];
            if let Some(root) = root {
                let _: () = msg_send![&root, setNeedsUpdateOfSupportedInterfaceOrientations];
            }
        }
        Ok(())
    }))
}

/// `UIDevice.currentDevice.userInterfaceIdiom == .pad`.
#[cfg(target_os = "ios")]
fn is_pad() -> bool {
    use objc2::rc::Retained;
    use objc2::{msg_send, msg_send_id};
    const IDIOM_PAD: isize = 1;
    let idiom: isize = unsafe {
        let device: Retained<objc2_foundation::NSObject> = msg_send_id![objc2::class!(UIDevice), currentDevice];
        msg_send![&device, userInterfaceIdiom]
    };
    idiom == IDIOM_PAD
}

/// The app's `UIRequiresFullScreen` Info.plist key.
#[cfg(target_os = "ios")]
fn requires_full_screen() -> bool {
    use objc2::rc::Retained;
    use objc2::{msg_send, msg_send_id};
    use objc2_foundation::{NSObject, NSString};
    unsafe {
        let bundle: Retained<NSObject> = msg_send_id![objc2::class!(NSBundle), mainBundle];
        let key = NSString::from_str("UIRequiresFullScreen");
        let value: Option<Retained<NSObject>> = msg_send_id![&bundle, objectForInfoDictionaryKey: &*key];
        value.is_some_and(|v| {
            let on: bool = msg_send![&v, boolValue];
            on
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// REGRESSION (robot-e2e demo, iPad Air row): the app asked iPadOS for
    /// landscape, nothing turned and no error came back, and the test
    /// waited out its timeout. A multitasking iPad app can't turn itself.
    #[test]
    fn regression_a_multitasking_ipad_app_cannot_turn_itself() {
        assert!(!app_can_turn(true, false));
        assert!(app_can_turn(true, true), "a full-screen iPad app chooses");
        assert!(app_can_turn(false, false), "an iPhone app chooses");
    }

    /// The masks are UIKit's: `UIInterfaceOrientationMaskPortrait` (2) and
    /// `UIInterfaceOrientationMaskLandscape` (24).
    #[test]
    fn the_requested_masks_are_uikits() {
        assert_eq!(mask(false), 2);
        assert_eq!(mask(true), 24);
    }
}
