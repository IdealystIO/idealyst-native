//! `text_input`'s soft-keyboard hint ([`KeyboardKind`]) and return key on
//! `UITextField` / `UITextView`.
//!
//! The values come from `backend_apple_core::keyboard_traits`, the table
//! the iOS GPU shell answers from too: one kind sets `keyboardType`,
//! `textContentType`, auto-capitalization, auto-correction and
//! spell-checking as a unit, so a kind flipping back to `Default` restores
//! every trait, not only the layout. This module sends them to the field.
//!
//! `secureTextEntry` is a separate trait, so `secure` composes with any
//! kind in either call order (UIKit keeps the chosen layout under the mask
//! and disables auto-correction itself while secure).

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Sel};
use objc2::{msg_send, sel};
use backend_apple_core::keyboard_traits::{content_type_name, kind_of_keyboard_type, return_key_type, traits};
use runtime_shared::primitives::text_input::{KeyboardKind, ReturnKey};

/// The object that implements text-input-trait selector `sel` for
/// `field`: the field, when its class implements it, else the object the
/// field forwards it to — the receiver the Objective-C runtime itself
/// picks.
///
/// INVARIANT (iOS 26): `UITextField` / `UITextView` implement almost none
/// of the `UITextInputTraits` accessors themselves (`setKeyboardType:`,
/// `setTextContentType:`, `setAutocapitalizationType:`, … have no method
/// on the class) and hand them to an internal `UITextInputTraits` through
/// `forwardingTargetForSelector:`. The message works, but objc2's
/// debug-build check (`class_getInstanceMethod` on the receiver's class)
/// finds no method and panics — "invalid message send to
/// -[IdealystTextField setKeyboardType:]: method not found", an abort on
/// mount for every field with a typed keyboard. Not "always send to the
/// forwarding target": a few setters (`setSecureTextEntry:`) ARE the
/// field's own, overriding the traits object's, and the field must get
/// those. Checked on the iOS 26.5 simulator.
fn trait_receiver(field: &AnyObject, sel: Sel) -> Retained<AnyObject> {
    let own = || {
        // SAFETY: `field` is a live object; retaining it is always sound.
        unsafe { Retained::retain(field as *const AnyObject as *mut AnyObject) }.expect("non-null")
    };
    if field.class().instance_method(sel).is_some() {
        return own();
    }
    // SAFETY: `forwardingTargetForSelector:` is NSObject API on every
    // object, returning the object the runtime would forward `sel` to,
    // or nil.
    let target: *mut AnyObject = unsafe { msg_send![field, forwardingTargetForSelector: sel] };
    // SAFETY: nil or a live object the field owns; retained for the send.
    unsafe { Retained::retain(target) }.unwrap_or_else(own)
}

/// The kind `field`'s `keyboardType` shows — the robot's
/// `native_keyboard` (`IntrospectionOps::keyboard_kind`) — read from the
/// receiver [`trait_receiver`] picks (the same forwarding invariant as the
/// setters). A type no kind writes reads as the nearest kind's keyboard:
/// none does, so it reads `None`.
pub(crate) fn read(field: &AnyObject) -> Option<KeyboardKind> {
    let from = trait_receiver(field, sel!(keyboardType));
    let ty: isize = unsafe { msg_send![&*from, keyboardType] };
    kind_of_keyboard_type(ty)
}

/// Mask `field`'s text (`secureTextEntry`), sent to the receiver
/// [`trait_receiver`] picks.
pub(crate) fn set_secure(field: &AnyObject, secure: bool) {
    let to = trait_receiver(field, sel!(setSecureTextEntry:));
    unsafe {
        let _: () = msg_send![&*to, setSecureTextEntry: Bool::new(secure)];
    }
}

/// Apply `kind` to a `UITextField` (any `UITextInputTraits` adopter),
/// each trait sent to the receiver [`trait_receiver`] picks.
///
/// INVARIANT: UIKit reads the traits when the keyboard is brought up, so a
/// change on a field that is already first responder only shows after
/// `reloadInputViews`. The mount handler sets the kind before anything can
/// focus the field; the reload covers a live kind changing mid-edit.
pub(crate) fn apply(field: &AnyObject, kind: KeyboardKind) {
    let t = traits(kind);
    let to = |sel: Sel| trait_receiver(field, sel);
    unsafe {
        let _: () = msg_send![&*to(sel!(setKeyboardType:)), setKeyboardType: t.keyboard_type];
        let content = t.content_type.map(content_type_name);
        let _: () = msg_send![&*to(sel!(setTextContentType:)), setTextContentType: content];
        let _: () =
            msg_send![&*to(sel!(setAutocapitalizationType:)), setAutocapitalizationType: t.autocapitalization];
        let _: () = msg_send![&*to(sel!(setAutocorrectionType:)), setAutocorrectionType: t.autocorrection];
        let _: () = msg_send![&*to(sel!(setSpellCheckingType:)), setSpellCheckingType: t.spell_checking];
        let first: bool = msg_send![field, isFirstResponder];
        if first {
            let _: () = msg_send![field, reloadInputViews];
        }
    }
}

/// Set `field`'s `returnKeyType`, sent to the receiver [`trait_receiver`]
/// picks, and reload a keyboard already up (the same read-at-bring-up
/// invariant as [`apply`]).
pub(crate) fn apply_return_key(field: &AnyObject, key: ReturnKey) {
    let to = trait_receiver(field, sel!(setReturnKeyType:));
    unsafe {
        let _: () = msg_send![&*to, setReturnKeyType: return_key_type(key)];
        let first: bool = msg_send![field, isFirstResponder];
        if first {
            let _: () = msg_send![field, reloadInputViews];
        }
    }
}
