//! iOS-mobile backend accessibility translation —
//! [`AccessibilityProps`] → UIKit `UIAccessibility*` setters on every
//! `UIView` we create.
//!
//! Strategy mirrors the web backend's `a11y.rs`: a single [`apply`]
//! function takes a node + resolved props and writes (or clears) every
//! relevant UIAccessibility property. All `create_*` paths call it
//! after constructing the view; the dynamic
//! [`update_accessibility`](runtime_vocabulary::caps::A11yOps::update_accessibility)
//! path reuses it identically. Clearing on `None` is intentional —
//! reactive a11y prop changes must not leak stale labels onto a view.
//!
//! UIKit walks each `UIView`'s accessibility properties directly, so
//! we don't maintain a parallel semantics tree and
//! [`dump_accessibility_tree`](runtime_vocabulary::caps::A11yOps::dump_accessibility_tree)
//! stays `None` for this backend.
//!
//! ### Names from content
//!
//! A view that is an accessibility element hides its subviews, and UIKit
//! doesn't name it after them: a `pressable` around a text would be a button
//! with no name. So an unlabelled one answers `accessibilityLabel` with the
//! names of what it holds ([`content_name`]). `IdealystTouchView` computes it
//! when UIKit asks, so it follows a changed text or child with no bookkeeping.
//!
//! ### Live regions
//!
//! UIKit has no per-view "aria-live"-equivalent setter — live updates
//! are imperative via `UIAccessibilityPostNotification(.announcement,
//! …)`. The `props.live_region` field is therefore observed at the
//! framework layer (the vocabulary re-announces when a live-region label
//! changes) and routed through [`announce`] here; [`apply`] itself
//! leaves it untouched.
//!
//! ### Trait mapping subtleties
//!
//! - `CHECKED` has no first-class `UIAccessibilityTrait`. We expose
//!   the state via `accessibilityValue` ("1" / "0") so VoiceOver
//!   announces "selected" / "not selected" without the framework
//!   having to plant a custom action. `MIXED` becomes the value
//!   string "mixed" by the same logic.
//! - `EXPANDED` / `COLLAPSED` similarly have no UIKit trait. We fold
//!   them into the accessibility value string ("expanded" /
//!   "collapsed") so screen-reader announcements stay aligned with
//!   web ARIA semantics, and a toggle button's `PRESSED` / `UNPRESSED`
//!   into "on" / "off" (web `aria-pressed`). The mapping is shared with
//!   macOS: `backend_apple_core::a11y_value`.
//! - `BUSY` and `UPDATES_FREQUENTLY` both map to
//!   `UIAccessibilityTraitUpdatesFrequently`. That's what UIKit
//!   exposes — `aria-busy="true"` doesn't have a closer equivalent on
//!   iOS.

use runtime_shared::accessibility::{
    name_from_content, AccessibilityProps, AccessibilityTraits, LiveRegionPriority, Role,
};
use objc2::ffi::{objc_getAssociatedObject, objc_setAssociatedObject, OBJC_ASSOCIATION_RETAIN_NONATOMIC};
use objc2::rc::Retained;
use objc2::{class, msg_send, msg_send_id};
use objc2_foundation::{NSNull, NSString};
use objc2_ui_kit::UIView;

use crate::imp::IosNode;

/// Apply / refresh every UIAccessibility property on `node` from
/// `props`.
///
/// `inferred_role` is the primitive's default role (see
/// [`runtime_shared::accessibility::default_role`]). If
/// `props.role.is_none()` and `inferred_role.is_some()`, the inferred
/// role is used to derive the UIAccessibilityTraits bag; if both are
/// `None`, no role-derived bits are added (the caller's traits flags
/// still apply).
///
/// Idempotent: every property is either written or explicitly cleared.
/// Calling twice with the same `props` produces the same UIKit state;
/// calling with different `props` always converges.
pub(crate) fn apply(node: &IosNode, props: &AccessibilityProps, inferred_role: Option<Role>) {
    let view: &UIView = node.as_view();

    // Resolve role: explicit override wins.
    let resolved_role = props.role.or(inferred_role);

    // Label / hint / identifier.
    set_string_or_clear(view, sel_set_accessibility_label(), props.label.as_deref());
    set_string_or_clear(view, sel_set_accessibility_hint(), props.hint.as_deref());
    set_identifier_or_clear(view, props.identifier.as_deref());

    // Hidden: `accessibilityElementsHidden` hides this view *and all
    // descendants* from the AX tree. The plain
    // `isAccessibilityElement = false` flag is the per-element opt-out
    // — we don't toggle it for `hidden`; instead we use the container-
    // wide hider so transparent View groups stay walked when not
    // explicitly hidden.
    let _: () = unsafe { msg_send![view, setAccessibilityElementsHidden: props.hidden] };

    // `isAccessibilityElement` is forced ON for elements that have an
    // author-supplied label OR a UIKit-implicit trait variant (button,
    // link, image, header, search, slider, spinner, …). For unlabelled
    // generic containers (View with no label), leave it as UIKit's
    // default — UIView defaults to `false` and lets UIKit walk into
    // children; UILabel/UIButton/UISwitch default to `true`. A view this
    // module forced gets its default back once neither holds.
    let role_forces_element = resolved_role.is_some_and(Role::reads_as_one_element);
    // A labelled overlay (a dialog) or landmark stays a container: its label
    // names it, and VoiceOver still walks into what it holds.
    let label_makes_element =
        props.label.is_some() && !resolved_role.is_some_and(|r| r.labels_a_container());
    set_element_forced(view, label_makes_element || role_forces_element);

    // Accessibility traits — OR together role-derived bits and per-
    // element state flags.
    let traits_bits = traits_to_uikit_bits(resolved_role, props.traits);
    let _: () = unsafe { msg_send![view, setAccessibilityTraits: traits_bits] };

    // Value. Used for CHECKED/MIXED/EXPANDED/COLLAPSED/PRESSED/UNPRESSED — none of which
    // have a first-class UIKit trait. Set to the canonical announce
    // string; clear when the flag isn't set.
    let value = derive_accessibility_value(props);
    set_string_or_clear(view, sel_set_accessibility_value(), value);

    // A landmark is a container type, not a trait: UIKit has no navigation
    // or region role, and `UIAccessibilityContainerTypeLandmark` (iOS 11)
    // is what WebKit gives `<nav>` and a named `role="region"`, so
    // VoiceOver says its label on the way in and lists it in the Landmarks
    // rotor. Written every time so a role change clears it.
    let container_type = container_type_for(resolved_role, props.label.is_some());
    let _: () = unsafe { msg_send![view, setAccessibilityContainerType: container_type] };
}

/// The address is the associated-object key marking a view this module
/// turned into an accessibility element, so clearing the label or role that
/// asked for it can undo exactly that.
static FORCED_ELEMENT_KEY: u8 = 0;

/// Make `view` an accessibility element while `wanted`, and give it back its
/// default once not.
///
/// UIKit has no "unset", so the default is remembered by marking only views
/// that read `false` before the first force. A `UILabel` is never marked: its
/// default is `true`, and `IdealystLabel` answers `false` while it has live
/// links, which is not its default.
fn set_element_forced(view: &UIView, wanted: bool) {
    let key = &FORCED_ELEMENT_KEY as *const u8 as *const std::ffi::c_void;
    let object = view as *const UIView as *mut _;
    let forced = !unsafe { objc_getAssociatedObject(object, key) }.is_null();
    if wanted {
        let already: bool = unsafe { msg_send![view, isAccessibilityElement] };
        let is_label: bool = unsafe { msg_send![view, isKindOfClass: class!(UILabel)] };
        if !forced && !already && !is_label {
            // Any non-nil object serves as the mark; the view itself would
            // be a retain cycle.
            let mark: Retained<NSNull> = unsafe { msg_send_id![class!(NSNull), null] };
            unsafe {
                objc_setAssociatedObject(
                    object,
                    key,
                    Retained::as_ptr(&mark) as *mut _,
                    OBJC_ASSOCIATION_RETAIN_NONATOMIC,
                )
            };
        }
        let _: () = unsafe { msg_send![view, setIsAccessibilityElement: true] };
    } else if forced {
        let _: () = unsafe { msg_send![view, setIsAccessibilityElement: false] };
        unsafe {
            objc_setAssociatedObject(object, key, std::ptr::null_mut(), OBJC_ASSOCIATION_RETAIN_NONATOMIC)
        };
    }
}

/// `UIAccessibilityContainerType` for a role: `Landmark` (3) for a
/// navigation landmark and for a labelled region, `None` (0) otherwise. A
/// region without a name is no landmark, as in ARIA. The raw values are the
/// documented `NS_ENUM(NSInteger)` constants in `UIAccessibilityConstants.h`.
fn container_type_for(role: Option<Role>, labelled: bool) -> isize {
    const NONE: isize = 0;
    const LANDMARK: isize = 3;
    match role {
        Some(Role::Navigation) => LANDMARK,
        Some(Role::Region) if labelled => LANDMARK,
        _ => NONE,
    }
}

/// `setAccessibilityViewIsModal:` — used by the portal/dialog code
/// path. Exposed as a helper so portal callers don't have to repeat
/// the unsafe-msg_send dance. Kept here so all UIAccessibility wiring
/// lives in one place.
#[allow(dead_code)]
pub(crate) fn set_modal(view: &UIView, modal: bool) {
    let _: () = unsafe { msg_send![view, setAccessibilityViewIsModal: modal] };
}

// ---------------------------------------------------------------------------
// Role → UIAccessibilityTraits + per-element-flag mapping.
// ---------------------------------------------------------------------------

/// Map a [`Role`] to the UIAccessibilityTraits bits it contributes.
/// Matches the table in `docs/accessibility-design.md` §1.
///
/// `Role` is `#[non_exhaustive]`; unmapped variants contribute zero
/// (no trait) rather than panicking — safer than guessing when UIKit
/// has no obvious equivalent for a future role.
fn role_to_traits_bits(role: Role) -> u64 {
    // UIAccessibilityTrait* bit values are stable across iOS releases
    // (documented in `<UIKit/UIAccessibilityConstants.h>`). Listed
    // inline here as bit positions so the mapping table is greppable;
    // we could pull `objc2_ui_kit::UIAccessibilityTraitButton` etc.,
    // but those are extern statics that require a runtime load.
    const BUTTON: u64 = 1 << 0;
    const LINK: u64 = 1 << 1;
    const IMAGE: u64 = 1 << 2;
    const SEARCH_FIELD: u64 = 1 << 7;
    const ADJUSTABLE: u64 = 1 << 4; // slider
    const UPDATES_FREQUENTLY: u64 = 1 << 9; // progress / spinner
    const HEADER: u64 = 1 << 28;
    const TAB_BAR: u64 = 1 << 36;
    const TOGGLE_BUTTON: u64 = 1 << 37;
    const STATIC_TEXT: u64 = 1 << 8;

    match role {
        Role::Button => BUTTON,
        Role::Link | Role::NavigationLink => LINK,
        Role::Image => IMAGE,
        // A column header announces as a heading, as UIKit's own data
        // tables do.
        Role::Header | Role::ColumnHeader => HEADER,
        Role::SearchField => SEARCH_FIELD,
        Role::Slider => ADJUSTABLE,
        Role::Switch | Role::Checkbox | Role::RadioButton => TOGGLE_BUTTON,
        Role::ProgressBar | Role::Spinner => UPDATES_FREQUENTLY,
        Role::Tab => BUTTON, // SELECTED bit (added separately by traits) lifts to "selected tab"
        Role::TabList => TAB_BAR,
        // Static-text roles announce as text without a "button" hint.
        Role::Text => STATIC_TEXT,
        // Roles with no first-class UIKit trait — UIKit walks the view
        // and announces label/value without role-specific framing.
        Role::TextField
        | Role::TextArea
        | Role::ComboBox
        | Role::List
        | Role::ListItem
        | Role::Table
        | Role::Row
        | Role::Cell
        | Role::Group
        | Role::Separator
        | Role::RadioGroup
        | Role::TabPanel
        | Role::MenuItem
        | Role::Menu
        | Role::MenuBar
        | Role::Toolbar
        // A landmark, carried by the container type (see `apply`).
        | Role::Navigation
        | Role::Alert
        | Role::Status
        | Role::Dialog
        | Role::AlertDialog
        | Role::Drawer
        | Role::Popover
        | Role::Tooltip
        | Role::Region => 0,
        // `Role` is non_exhaustive — future variants get UIAccessibilityTraitNone.
        _ => 0,
    }
}

/// The name `view` takes from what it holds, for an accessibility element
/// with no label of its own. `None` when nothing in it has one.
pub(crate) fn content_name(view: &UIView) -> Option<String> {
    let mut names = Vec::new();
    collect_names(view, &mut names);
    name_from_content(names)
}

/// The names under `view`, in tree order. A subview with a name (its label,
/// or a text's words) gives that and isn't looked into. One that is an
/// element or a native control but has no name gives nothing: its insides are
/// UIKit's own.
fn collect_names(view: &UIView, names: &mut Vec<String>) {
    for sub in view.subviews().iter() {
        let sub: &UIView = sub;
        let hidden: bool = unsafe { msg_send![sub, isHidden] };
        let elements_hidden: bool = unsafe { msg_send![sub, accessibilityElementsHidden] };
        if hidden || elements_hidden {
            continue;
        }
        let label: Option<Retained<NSString>> = unsafe { msg_send_id![sub, accessibilityLabel] };
        let label = label.map(|l| l.to_string()).filter(|l| !l.is_empty());
        if let Some(name) = label.or_else(|| native_text(sub)) {
            names.push(name);
            continue;
        }
        let element: bool = unsafe { msg_send![sub, isAccessibilityElement] };
        let control: bool = unsafe { msg_send![sub, isKindOfClass: class!(UIControl)] };
        let text_view: bool = unsafe { msg_send![sub, isKindOfClass: class!(UITextView)] };
        if !element && !control && !text_view {
            collect_names(sub, names);
        }
    }
}

/// The words a native text view or button shows. Read from the view: UIKit
/// answers `accessibilityLabel` with them only while an assistive technology
/// is running. An editable text view's text is its value, not a name.
fn native_text(view: &UIView) -> Option<String> {
    let is = |class: &objc2::runtime::AnyClass| -> bool { unsafe { msg_send![view, isKindOfClass: class] } };
    let text: Option<Retained<NSString>> = if is(class!(UILabel)) {
        unsafe { msg_send_id![view, text] }
    } else if is(class!(UITextView)) {
        let editable: bool = unsafe { msg_send![view, isEditable] };
        if editable { None } else { unsafe { msg_send_id![view, text] } }
    } else if is(class!(UIButton)) {
        unsafe { msg_send_id![view, currentTitle] }
    } else {
        None
    };
    text.map(|t| t.to_string())
}

/// Combine role-derived + per-element trait bits.
fn traits_to_uikit_bits(role: Option<Role>, traits: AccessibilityTraits) -> u64 {
    const NOT_ENABLED: u64 = 1 << 6;
    const SELECTED: u64 = 1 << 3;
    const UPDATES_FREQUENTLY: u64 = 1 << 9;

    let mut bits = role.map(role_to_traits_bits).unwrap_or(0);

    if traits.contains(AccessibilityTraits::DISABLED) {
        bits |= NOT_ENABLED;
    }
    // UIKit has no "current" trait. Its own navigation controls mark the
    // open destination selected (a tab bar's tab, a sidebar list's row),
    // so VoiceOver says "selected" for `CURRENT` too.
    if traits.intersects(AccessibilityTraits::SELECTED | AccessibilityTraits::CURRENT) {
        bits |= SELECTED;
    }
    if traits.contains(AccessibilityTraits::BUSY)
        || traits.contains(AccessibilityTraits::UPDATES_FREQUENTLY)
    {
        bits |= UPDATES_FREQUENTLY;
    }
    // CHECKED / MIXED / EXPANDED / COLLAPSED / REQUIRED / READONLY /
    // INVALID have no first-class UIAccessibilityTrait. They route
    // through `accessibilityValue` (see `derive_accessibility_value`).
    bits
}

/// Translate a small set of state flags into the
/// `accessibilityValue` string. VoiceOver reads this aloud after the
/// label ("Notifications, on" / "Tree node, expanded"), which is the
/// closest user-observable parity with web's `aria-checked` /
/// `aria-expanded` state announcements.
fn derive_accessibility_value(props: &AccessibilityProps) -> Option<&'static str> {
    backend_apple_core::a11y_value::accessibility_value(props)
}

// ---------------------------------------------------------------------------
// announce_for_accessibility — UIAccessibility.post(notification:…).
// ---------------------------------------------------------------------------

/// Post a one-shot accessibility announcement via UIKit's global
/// notification channel.
///
/// VoiceOver reads `msg` aloud immediately if no other speech is in
/// flight; otherwise it queues behind the current utterance.
///
/// **iOS 17+**: attach
/// `UIAccessibilitySpeechAttributeAnnouncementPriority` (an
/// `NSAttributedStringKey` whose values are the
/// `UIAccessibilityPriorityHigh` / `UIAccessibilityPriorityDefault` /
/// `UIAccessibilityPriorityLow` strings) to an `NSAttributedString`
/// argument, mapping:
///   - `Polite`    → `UIAccessibilityPriorityDefault`
///   - `Assertive` → `UIAccessibilityPriorityHigh`
/// This matches AppKit's `NSAccessibilityPriorityKey` (Polite→Medium,
/// Assertive→High) on macOS — both backends converge on the same
/// observable VoiceOver behavior per Rule 7 of CLAUDE.md.
///
/// **iOS < 17**: fall back to posting a plain `NSString`. iOS ignores
/// any priority attribute we'd attach, so we keep the legacy code
/// path bit-for-bit identical and `Polite` / `Assertive` collapse to
/// the same announcement (which is what older releases already did).
///
/// ### Runtime version check
///
/// We use `NSProcessInfo.isOperatingSystemAtLeastVersion:` instead of
/// a compile-time `#[cfg(...)]`. The deployment target's `iphoneos`
/// SDK version is **not** the OS version of the device the build runs
/// on (Mac Catalyst, App Store distribution to older devices, etc.),
/// so a static cfg would either lock us out of the iOS-17 API or
/// promise it to OS releases that don't have it. The runtime check is
/// also what Apple recommends for `@available` parity in Swift.
pub(crate) fn announce(msg: &str, priority: LiveRegionPriority) {
    use objc2_foundation::{NSProcessInfo, NSRange};
    use objc2_ui_kit::{UIAccessibilityAnnouncementNotification, UIAccessibilityPostNotification};

    let ns_msg = NSString::from_str(msg);

    // iOS 17.0 introduced UIAccessibilitySpeechAttributeAnnouncementPriority.
    // `isOperatingSystemAtLeastVersion:` is on NSProcessInfo since
    // iOS 8 — safe to call unconditionally.
    let version = objc2_foundation::NSOperatingSystemVersion {
        majorVersion: 17,
        minorVersion: 0,
        patchVersion: 0,
    };
    // SAFETY: NSProcessInfo singleton is documented thread-safe; the
    // version-compare selector has been stable since iOS 8.
    let is_ios_17_plus = unsafe {
        NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(version)
    };

    if is_ios_17_plus {
        // iOS 17+ path: build an NSMutableAttributedString with the
        // priority attribute over the full range. UIKit looks for the
        // attribute on the announcement argument and routes the
        // utterance through VoiceOver's priority queue.
        use objc2_foundation::NSMutableAttributedString;
        use objc2_ui_kit::{
            UIAccessibilityPriorityDefault, UIAccessibilityPriorityHigh,
            UIAccessibilitySpeechAttributeAnnouncementPriority,
        };

        // alloc + init on a concrete subclass; result is a
        // freshly-retained NSMutableAttributedString we own.
        // `ClassType::alloc` is the objc2 trait method that returns
        // a typed `Allocated<Self>` for the subsequent init call.
        // `initWithString:` is safe-bridge'd by objc2, so no unsafe
        // block is needed at this call site.
        use objc2::ClassType;
        let mut attr = NSMutableAttributedString::initWithString(
            NSMutableAttributedString::alloc(),
            &ns_msg,
        );

        // The priority value is itself an NSString constant exported
        // by UIKit (`UIAccessibilityPriority` is an
        // `NS_TYPED_ENUM(NSString *)` typedef — alias for NSString).
        // The extern static deref yields `&'static NSString`; NSString
        // IS-A NSObject IS-A AnyObject, so we just take a borrow of
        // the underlying object for the `addAttribute:value:range:` call.
        //
        // We don't reach this branch on pre-iOS-17 where the symbols
        // might be absent — UIKit added these statics in iOS 17.
        // SAFETY: dynamic-linker-resolved NSString singletons; on iOS
        // 17+ both are guaranteed non-null and live for the process
        // lifetime. The version gate above keeps us out on releases
        // where the symbols haven't been defined.
        let priority_str: &NSString = unsafe {
            match priority {
                LiveRegionPriority::Polite => UIAccessibilityPriorityDefault,
                LiveRegionPriority::Assertive => UIAccessibilityPriorityHigh,
            }
        };
        let priority_value: &objc2::runtime::AnyObject = &*priority_str;

        // Apply across the full string. `NSMutableAttributedString`
        // measures length in UTF-16 code units (matching `NSString.length`).
        let len = attr.length();
        let range = NSRange { location: 0, length: len };

        // SAFETY: `key` is the UIKit-exported NSString constant (valid
        // for process lifetime). `priority_value` is the same.
        // `range` covers exactly `[0, len)` of the mutable string we
        // just built; no other thread holds a reference.
        unsafe {
            attr.addAttribute_value_range(
                UIAccessibilitySpeechAttributeAnnouncementPriority,
                priority_value,
                range,
            );
        }

        // SAFETY: extern C call into UIKit. The notification static
        // is loaded by the dynamic linker; `&*attr` is a borrowed
        // NSObject pointer (NSAttributedString IS-A NSObject) valid
        // for the call's lifetime. UIKit copies the argument.
        unsafe {
            UIAccessibilityPostNotification(
                UIAccessibilityAnnouncementNotification,
                Some(&*attr as &objc2::runtime::AnyObject),
            );
        }
    } else {
        // iOS < 17 path: plain NSString argument. The notification
        // copies the argument string immediately; we don't need to
        // retain it across the call. Priority is ignored by UIKit on
        // these releases, matching the historical behavior.
        let _ = priority;
        // SAFETY: extern C call into UIKit. `UIAccessibilityAnnouncementNotification`
        // is a static loaded once by the dynamic linker; `&*ns_msg`
        // is a borrowed NSObject pointer valid for the call's lifetime.
        unsafe {
            UIAccessibilityPostNotification(
                UIAccessibilityAnnouncementNotification,
                Some(&*ns_msg as &objc2::runtime::AnyObject),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Small helpers.
// ---------------------------------------------------------------------------

/// Write `value` via the given setter selector, or clear it (pass
/// nil) when `value` is `None`. Both `setAccessibilityLabel:` and
/// `setAccessibilityHint:` accept `nil` to revert to the platform
/// default; this is what makes reactive prop updates that clear a
/// previously-set field actually drop the value.
fn set_string_or_clear(view: &UIView, sel: objc2::runtime::Sel, value: Option<&str>) {
    // `performSelector:withObject:` is declared as returning `id`
    // ('@') on NSObject regardless of the underlying target's
    // return type, so the Rust receiver type has to be a pointer
    // — even though the actual selectors we send (the
    // `setAccessibility*:` family) are void-returning. Typing the
    // receiver `()` makes objc2's debug-mode signature verifier
    // panic ("expected return to have type code '@', but found
    // 'v'") on the first a11y label, aborting the whole batch
    // apply. The returned pointer is meaningless for these
    // setters; we ignore it.
    type Id = *mut objc2_foundation::NSObject;
    match value {
        Some(v) => {
            let ns = NSString::from_str(v);
            let _: Id = unsafe { msg_send![view, performSelector: sel, withObject: &*ns] };
        }
        None => {
            let nil: *const objc2_foundation::NSObject = std::ptr::null();
            let _: Id =
                unsafe { msg_send![view, performSelector: sel, withObject: nil] };
        }
    }
}

/// Write (or clear, on `None`) `accessibilityLabel` on its own, outside
/// a full [`apply`] pass.
///
/// The label text-transform path needs this: it knows the untransformed
/// string that has to be announced, but not the author's
/// `AccessibilityProps`. Precedence is decided upstream by
/// [`crate::label_text_policy::a11y_label_write`], which never asks for
/// a write over an author-supplied label.
pub(crate) fn set_label_override(view: &UIView, value: Option<&str>) {
    set_string_or_clear(view, sel_set_accessibility_label(), value);
}

/// `setAccessibilityIdentifier:` — uses the same nil-on-None
/// semantics as the label/hint setters above. Pulled into its own
/// function because `accessibilityIdentifier` lives on the
/// `UIAccessibilityIdentification` informal protocol, but it's
/// implemented by every `UIView` so `performSelector:` finds it.
fn set_identifier_or_clear(view: &UIView, value: Option<&str>) {
    set_string_or_clear(view, sel_set_accessibility_identifier(), value);
}

fn sel_set_accessibility_label() -> objc2::runtime::Sel {
    objc2::sel!(setAccessibilityLabel:)
}
fn sel_set_accessibility_hint() -> objc2::runtime::Sel {
    objc2::sel!(setAccessibilityHint:)
}
fn sel_set_accessibility_value() -> objc2::runtime::Sel {
    objc2::sel!(setAccessibilityValue:)
}
fn sel_set_accessibility_identifier() -> objc2::runtime::Sel {
    objc2::sel!(setAccessibilityIdentifier:)
}

#[cfg(test)]
mod tests {
    //! Pure trait/state-mapping coverage. Mirrors the macOS/web/Android
    //! a11y role tests — guards a `Role`/`AccessibilityTraits` variant
    //! silently losing its UIKit mapping. These helpers touch no UIKit,
    //! but the crate only links against iOS, so this runs under an iOS
    //! test runner (sim/device), not host `cargo test`.
    use super::*;

    #[test]
    fn role_maps_to_expected_trait_bits() {
        // Bit positions are the documented UIAccessibilityTrait* values.
        assert_eq!(role_to_traits_bits(Role::Button), 1 << 0);
        assert_eq!(role_to_traits_bits(Role::Link), 1 << 1);
        assert_eq!(role_to_traits_bits(Role::Image), 1 << 2);
        assert_eq!(role_to_traits_bits(Role::Slider), 1 << 4); // adjustable
        assert_eq!(role_to_traits_bits(Role::Header), 1 << 28);
        assert_eq!(role_to_traits_bits(Role::Switch), 1 << 37); // toggle button
        // Roles with no first-class UIKit trait map to 0.
        assert_eq!(role_to_traits_bits(Role::Group), 0);
    }

    #[test]
    fn forces_accessibility_element_for_focusable_roles() {
        assert!(Role::Button.reads_as_one_element());
        assert!(!Role::Navigation.reads_as_one_element(), "a landmark is walked into");
        assert!(Role::Slider.reads_as_one_element());
        assert!(!Role::Group.reads_as_one_element());
        assert!(!Role::Text.reads_as_one_element());
    }

    /// LumiTask #3782: a navigation landmark is a landmark container, and a
    /// current item reads as selected.
    #[test]
    fn regression_navigation_is_a_landmark_and_current_reads_selected() {
        assert_eq!(container_type_for(Some(Role::Navigation), false), 3);
        assert_eq!(container_type_for(Some(Role::Group), true), 0);
        assert_eq!(container_type_for(None, false), 0);
        assert_eq!(role_to_traits_bits(Role::Navigation), 0);
        assert_eq!(traits_to_uikit_bits(Some(Role::Button), AccessibilityTraits::CURRENT), 1 << 0 | 1 << 3);
    }

    /// LumiTask #4329: a named region is a landmark container.
    #[test]
    fn regression_4329_a_named_region_is_a_landmark() {
        assert_eq!(container_type_for(Some(Role::Region), true), 3);
        assert_eq!(container_type_for(Some(Role::Region), false), 0, "a landmark needs a name");
        assert!(!Role::Region.reads_as_one_element(), "walked into");
    }

}
