//! The robot's `set_orientation` on iOS (`IntrospectionOps::set_orientation`):
//! the app turns its own window scene, through the request the iOS GPU shell
//! shares (`backend_apple_core::scene_orientation`, whose docs say how UIKit
//! takes it and where an app can't turn).

use objc2_ui_kit::UIView;
use runtime_vocabulary::caps::{NativeInjection, ScreenOrientation};

/// Turn the scene holding `view` to `orientation`; `None` where the app
/// can't (a multitasking iPad app).
pub(crate) fn set_orientation(view: &UIView, orientation: ScreenOrientation) -> Option<NativeInjection> {
    backend_apple_core::scene_orientation::request(view, orientation == ScreenOrientation::Landscape)
}
