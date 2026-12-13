//! `IdealystGpuView`: the full-screen `UIView` the shell draws into.
//!
//! Its layer is a `CAMetalLayer` (`+layerClass`), which wgpu's Metal
//! surface renders into directly. Every UIKit callback the shell needs
//! lands here and is forwarded to [`super`]: layout (resize, rotation),
//! safe-area changes, touches, the `UIKeyInput` edits, a hardware
//! keyboard's shortcuts and named keys (`pressesBegan:`), the display-link
//! tick, the app-lifecycle notifications and the OS text size changing.

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol};
use objc2::{declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use objc2_foundation::{CGRect, MainThreadMarker, NSNotification, NSSet, NSString};
use objc2_ui_kit::{UIEvent, UIKeyInput, UIResponder, UITextInputTraits, UITouch, UIView};

use super::TouchPhase;

declare_class!(
    pub(crate) struct GpuView;

    unsafe impl ClassType for GpuView {
        #[inherits(UIResponder, NSObject)]
        type Super = UIView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystGpuView";
    }

    impl DeclaredClass for GpuView {
        type Ivars = ();
    }

    unsafe impl GpuView {
        /// The backing layer is a `CAMetalLayer`. The return type must
        /// be `&'static AnyClass` (objc encoding `#`); a raw pointer
        /// encodes as `^v` and objc2 rejects the class at registration.
        #[method(layerClass)]
        fn layer_class() -> &'static AnyClass {
            objc2::class!(CAMetalLayer)
        }

        /// Bounds changed (first layout, rotation, split view): resize
        /// the surface and draw the new size inside this layout pass.
        #[method(layoutSubviews)]
        fn layout_subviews(&self) {
            unsafe { objc2::msg_send![super(self), layoutSubviews] }
            super::on_layout(self);
        }

        #[method(safeAreaInsetsDidChange)]
        fn safe_area_insets_did_change(&self) {
            unsafe { objc2::msg_send![super(self), safeAreaInsetsDidChange] }
            super::on_safe_area(self);
        }

        #[method(touchesBegan:withEvent:)]
        fn touches_began(&self, touches: &NSSet<UITouch>, _event: Option<&UIEvent>) {
            super::on_touches(self, touches, TouchPhase::Began);
        }

        #[method(touchesMoved:withEvent:)]
        fn touches_moved(&self, touches: &NSSet<UITouch>, _event: Option<&UIEvent>) {
            super::on_touches(self, touches, TouchPhase::Moved);
        }

        #[method(touchesEnded:withEvent:)]
        fn touches_ended(&self, touches: &NSSet<UITouch>, _event: Option<&UIEvent>) {
            super::on_touches(self, touches, TouchPhase::Ended);
        }

        #[method(touchesCancelled:withEvent:)]
        fn touches_cancelled(&self, touches: &NSSet<UITouch>, _event: Option<&UIEvent>) {
            super::on_touches(self, touches, TouchPhase::Cancelled);
        }

        /// The shell makes this view first responder while a text input
        /// has focus, which brings up the software keyboard.
        /// A hardware keyboard's presses. `UIKeyInput` only hears typed
        /// text and Backspace, with no modifiers, so the keys it can't
        /// carry (a Cmd/Ctrl shortcut, Shift+arrow, Tab, Escape…) are taken
        /// here (`key_input_policy::hid_usage_key`) and the rest go on to
        /// UIKit, which types them through `insertText:`.
        #[method(pressesBegan:withEvent:)]
        fn presses_began(&self, presses: &NSSet<AnyObject>, event: Option<&AnyObject>) {
            let mut all_taken = presses.count() > 0;
            for press in presses.iter() {
                // `UIPress.key` (iOS 13.4): nil for a press that is not a
                // keyboard key.
                let key: Option<Retained<AnyObject>> = unsafe { msg_send_id![press, key] };
                let taken = key.is_some_and(|key| {
                    let usage: isize = unsafe { msg_send![&*key, keyCode] };
                    let flags: isize = unsafe { msg_send![&*key, modifierFlags] };
                    super::on_hardware_key(usage as u32, flags as i64)
                });
                all_taken &= taken;
            }
            if !all_taken {
                unsafe { msg_send![super(self), pressesBegan: presses, withEvent: event] }
            }
        }

        #[method(canBecomeFirstResponder)]
        fn can_become_first_responder(&self) -> bool {
            true
        }

        /// `CADisplayLink` target.
        #[method(step:)]
        fn step(&self, _link: &NSObject) {
            super::on_display_link();
        }

        #[method(appDidEnterBackground:)]
        fn app_did_enter_background(&self, _n: &NSNotification) {
            super::on_active(false);
        }

        #[method(appWillEnterForeground:)]
        fn app_will_enter_foreground(&self, _n: &NSNotification) {
            super::on_active(true);
        }

        #[method(appWillResignActive:)]
        fn app_will_resign_active(&self, _n: &NSNotification) {
            super::on_focus(false);
        }

        #[method(appDidBecomeActive:)]
        fn app_did_become_active(&self, _n: &NSNotification) {
            super::on_focus(true);
        }

        #[method(contentSizeCategoryChanged:)]
        fn content_size_category_changed(&self, _n: &NSNotification) {
            super::on_text_size_changed();
        }

        #[method(keyboardWillChangeFrame:)]
        fn keyboard_will_change_frame(&self, n: &NSNotification) {
            super::on_keyboard_frame(self, n);
        }
    }

    unsafe impl NSObjectProtocol for GpuView {}

    unsafe impl UITextInputTraits for GpuView {}

    unsafe impl UIKeyInput for GpuView {
        /// Always `true`: the engine owns the text, and `false` would
        /// stop UIKit sending `deleteBackward` for an empty-looking view.
        #[method(hasText)]
        fn has_text(&self) -> bool {
            true
        }

        #[method(insertText:)]
        fn insert_text(&self, text: &NSString) {
            super::on_insert_text(&text.to_string());
        }

        #[method(deleteBackward)]
        fn delete_backward(&self) {
            super::on_delete_backward();
        }
    }
);

impl GpuView {
    pub(crate) fn new(mtm: MainThreadMarker, frame: CGRect) -> Retained<Self> {
        let this = mtm.alloc().set_ivars(());
        unsafe { msg_send_id![super(this), initWithFrame: frame] }
    }
}
