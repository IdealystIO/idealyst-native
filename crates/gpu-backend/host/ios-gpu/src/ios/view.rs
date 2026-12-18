//! `IdealystGpuView`: the full-screen `UIView` the shell draws into.
//!
//! Its layer is a `CAMetalLayer` (`+layerClass`), which wgpu's Metal
//! surface renders into directly. Every UIKit callback the shell needs
//! lands here and is forwarded to [`super`]: layout (resize, rotation),
//! safe-area changes, touches, the `UIKeyInput` edits, a hardware
//! keyboard's shortcuts and named keys (`pressesBegan:`), the edit menu's
//! commands and its closing, the display-link tick, the app-lifecycle
//! notifications and the OS text size changing.

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol, Sel};
use objc2::{declare_class, msg_send, msg_send_id, mutability, sel, ClassType, DeclaredClass};
use objc2_foundation::{CGRect, MainThreadMarker, NSNotification, NSSet, NSString};
use objc2_ui_kit::{UIEvent, UIKeyInput, UIResponder, UITextInputTraits, UITouch, UIView};

use backend_apple_core::keyboard_traits::{content_type_name, return_key_type, traits};
use render_wgpu::EditCommand;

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
        ///
        /// Every keyboard key held is remembered until it comes up
        /// (`pressesEnded:`), so the text UIKit types for it through
        /// `insertText:` reaches the field as the hardware key's, not the
        /// on-screen keyboard's (`HeldPresses`).
        #[method(pressesBegan:withEvent:)]
        fn presses_began(&self, presses: &NSSet<AnyObject>, event: Option<&AnyObject>) {
            let mut all_taken = presses.count() > 0;
            for press in presses.iter() {
                // `UIPress.key` (iOS 13.4): nil for a press that is not a
                // keyboard key.
                let key: Option<Retained<AnyObject>> = unsafe { msg_send_id![press, key] };
                if key.is_some() {
                    super::on_press_began(press as *const AnyObject as usize);
                }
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

        #[method(pressesEnded:withEvent:)]
        fn presses_ended(&self, presses: &NSSet<AnyObject>, event: Option<&AnyObject>) {
            for press in presses.iter() {
                super::on_press_ended(press as *const AnyObject as usize);
            }
            unsafe { msg_send![super(self), pressesEnded: presses, withEvent: event] }
        }

        #[method(pressesCancelled:withEvent:)]
        fn presses_cancelled(&self, presses: &NSSet<AnyObject>, event: Option<&AnyObject>) {
            for press in presses.iter() {
                super::on_press_ended(press as *const AnyObject as usize);
            }
            unsafe { msg_send![super(self), pressesCancelled: presses, withEvent: event] }
        }

        #[method(canBecomeFirstResponder)]
        fn can_become_first_responder(&self) -> bool {
            true
        }

        /// The edit menu's commands are the standard edit actions, so
        /// UIKit builds the menu itself, with its own words, from what
        /// this answers: only the commands the engine's menu offers.
        /// While the menu shows, every other action is refused, or UIKit
        /// adds items the engine can't serve (AutoFill); otherwise they
        /// are UIResponder's to answer.
        #[method(canPerformAction:withSender:)]
        fn can_perform_action(&self, action: Sel, sender: Option<&AnyObject>) -> bool {
            match edit_command(action) {
                Some(cmd) => super::edit_menu_offers(cmd),
                None if super::edit_menu_showing() => false,
                None => unsafe { msg_send![super(self), canPerformAction: action, withSender: sender] },
            }
        }

        #[method(cut:)]
        fn cut(&self, _sender: Option<&AnyObject>) {
            super::on_edit_command(EditCommand::Cut);
        }

        #[method(copy:)]
        fn copy(&self, _sender: Option<&AnyObject>) {
            super::on_edit_command(EditCommand::Copy);
        }

        #[method(paste:)]
        fn paste(&self, _sender: Option<&AnyObject>) {
            super::on_edit_command(EditCommand::Paste);
        }

        #[method(selectAll:)]
        fn select_all(&self, _sender: Option<&AnyObject>) {
            super::on_edit_command(EditCommand::SelectAll);
        }

        /// While the view is first responder only for the edit menu (a
        /// selection in read-only text, no field focused), an empty input
        /// view stands in for the keyboard, so none comes up.
        #[method_id(inputView)]
        fn input_view(&self) -> Option<Retained<UIView>> {
            super::menu_input_view(self)
        }

        /// `UIEditMenuInteractionDelegate`: the menu points at the
        /// engine's selection rect, not just at the source point.
        #[method(editMenuInteraction:targetRectForConfiguration:)]
        fn edit_menu_target_rect(&self, _interaction: &AnyObject, _configuration: &AnyObject) -> CGRect {
            super::edit_menu_rect()
        }

        #[method(editMenuInteraction:willDismissMenuForConfiguration:animator:)]
        fn edit_menu_will_dismiss(&self, _interaction: &AnyObject, configuration: &AnyObject, _animator: &AnyObject) {
            let identifier: Option<Retained<NSString>> = unsafe { msg_send_id![configuration, identifier] };
            super::on_edit_menu_closed(identifier.map(|i| i.to_string()));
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

    /// The keyboard UIKit brings up for the view is the focused field's:
    /// its layout, AutoFill hint, capitalization and correction, return key
    /// and mask, from the iOS backend's table
    /// (`backend_apple_core::keyboard_traits`), so a typed field gets the
    /// same keyboard as a `UITextField` would. UIKit asks as the view
    /// becomes first responder and on `reloadInputViews`
    /// (`super::sync_keyboard`).
    unsafe impl UITextInputTraits for GpuView {
        #[method(keyboardType)]
        fn keyboard_type(&self) -> isize {
            traits(super::keyboard_traits().kind).keyboard_type
        }

        #[method_id(textContentType)]
        fn text_content_type(&self) -> Option<Retained<NSString>> {
            match traits(super::keyboard_traits().kind).content_type {
                // SAFETY: a live NSString constant; retaining it is sound.
                Some(content) => unsafe {
                    Retained::retain(content_type_name(content) as *const NSString as *mut NSString)
                },
                None => None,
            }
        }

        #[method(autocapitalizationType)]
        fn autocapitalization_type(&self) -> isize {
            traits(super::keyboard_traits().kind).autocapitalization
        }

        #[method(autocorrectionType)]
        fn autocorrection_type(&self) -> isize {
            traits(super::keyboard_traits().kind).autocorrection
        }

        #[method(spellCheckingType)]
        fn spell_checking_type(&self) -> isize {
            traits(super::keyboard_traits().kind).spell_checking
        }

        #[method(returnKeyType)]
        fn return_key_type(&self) -> isize {
            return_key_type(super::keyboard_traits().return_key)
        }

        /// A masked field's keyboard: no suggestions, no learning.
        #[method(isSecureTextEntry)]
        fn is_secure_text_entry(&self) -> bool {
            super::keyboard_traits().secure
        }
    }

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

/// The edit command a standard edit action stands for.
fn edit_command(action: Sel) -> Option<EditCommand> {
    [
        (sel!(cut:), EditCommand::Cut),
        (sel!(copy:), EditCommand::Copy),
        (sel!(paste:), EditCommand::Paste),
        (sel!(selectAll:), EditCommand::SelectAll),
    ]
    .into_iter()
    .find(|(s, _)| *s == action)
    .map(|(_, cmd)| cmd)
}

impl GpuView {
    pub(crate) fn new(mtm: MainThreadMarker, frame: CGRect) -> Retained<Self> {
        let this = mtm.alloc().set_ivars(());
        unsafe { msg_send_id![super(this), initWithFrame: frame] }
    }
}
